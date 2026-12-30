//! RomM save sync (docs/ROMM.md "Saves", docs/user/romm.md): the in-game save of a game that came from RomM goes to
//! RomM after it was played and comes back on every Pocket paired with the same RomM, so a game goes on where it was
//! left on another handheld.
//!
//! * **Where on RomM.** On RomM 5.5+ with save channels and snapshots, saves sync against the game file's own
//!   `default` channel via `GET /api/roms/{id}` (`user_channels`, `channel_file_id`) and atomic snapshot pushes
//!   (`POST /api/snapshots` with explicit `expected_current_id` and `parent_snapshot_id`). Older RomM servers without
//!   channels keep the proven `autosave` legacy slot (`POST /api/saves` with `overwrite=false`). RomM keeps every
//!   upload as a version of its own and names each by the MD5 of its bytes (`content_hash`).
//! * **Deciding.** This Pocket keeps, per game, the version both sides last agreed on ([`Base`], `<data>/romm/save-sync.json`).
//!   The save here and RomM's newest each changed since then or not ([`decide`]): only RomM's → it comes down; only
//!   ours → it goes up; both → the two were played apart. No clock decides anything but that last case.
//! * **Played apart: keep both, the newest wins, visibly.** The save with the later time becomes the save on both sides;
//!   the other is kept on this Pocket either way, in the game's save history (the game card's Older saves) or a backup
//!   folder ([`Place::install`], [`Place::keep`]); RomM keeps its older versions too, but a server can be set to keep
//!   fewer. A file time from a clock that was never set ([`CLOCK_SET`]) never counts as newer. The shelf says which one
//!   won and where the other is ([`Outcome`]).
//! * **Never a lost save.** RomM refuses an upload over a version this Pocket hasn't seen (409, `device_id` with
//!   `overwrite=false`): that is the same case of two played apart. A save that comes down is taken only whole: its
//!   size and MD5 as RomM says, then [`Place::install`] keeps the save here first and puts the new one in with one
//!   rename. Nothing is ever deleted on either side.
//! * **Never half replaced.** A note on the card says what is replaced by what before anything changes ([`op`]), so an end
//!   at any step is finished or taken back at the game's next start or sync, and the version agreed on is always RomM's
//!   head of that time. The game's Continue makes way before its save does.
//! * **Asked, not decided.** An upload without an answer can reach RomM long after another save took its place here
//!   ([`late`]), and a replacement can end unclear. Then nothing goes up or comes down until the player chooses
//!   ([`Conflict`], [`choice`]); the save here plays on.
//! * **Offline.** The game plays with its own save; a save that couldn't go up waits ([`Base::waiting`]) and goes with
//!   the next sync of that game (after the next game, at start, from the RomM page).
//! * **Never while a game runs.** [`Gate`]: closed while a game runs or is about to start, so a sync still under way
//!   (after the last game, a retry, a start that stopped waiting) writes no save then. A job made before the switch went
//!   off or the Pocket was unpaired does nothing ([`Ctx::wanted`]). A save RomM names no MD5 for is left alone.
//!
//! Every function here talks to the server or touches files: a worker's job. [`sync_game`] runs one game's sync at a
//! time. A wake pass releases the lock during HTTP and checks its book entry again before committing.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, Weak};

use serde::{Deserialize, Serialize};

use crate::romm::{Failure, Fetched, Net};

pub mod choice;
mod late;
mod op;

pub use op::{Files, Park};

/// Legacy RomM slot for the save that is played on (`autosave`, RomM 5.0 to 5.4).
pub const SLOT: &str = "autosave";
/// RomM 5.5+ active playthrough slot and default channel label.
pub const DEFAULT_SLOT: &str = "default";

/// Whether `slot` is one of RomM's active playthrough slots (`autosave` or `default`).
/// Custom named slots (manual backups, checkpoints) and null archival rows stay untouched.
fn is_active_slot(slot: Option<&str>) -> bool {
    slot.is_some_and(|s| s.eq_ignore_ascii_case(SLOT) || s.eq_ignore_ascii_case(DEFAULT_SLOT))
}
/// The book of this Pocket's syncs, in `<data>/romm/`.
const BOOK_FILE: &str = "save-sync.json";
/// Downloads and uploads of saves are put together here, in `<data>/romm/`.
const WORK_DIR: &str = "save-work";
/// 2024-01-01: a file time before it comes from a clock that was never set (a handheld without a clock battery).
pub const CLOCK_SET: u64 = 1_704_067_200;
/// The largest save that syncs (a battery save is far smaller; anything bigger is not one).
pub const MAX_SAVE: u64 = crate::pocket_sync::MAX_SAVE;

// ---- the book -----------------------------------------------------------------------------------------------------

/// One game's last agreed version.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Base {
    /// The MD5 of the save both sides had.
    pub md5: String,
    /// RomM's id of that version.
    #[serde(default)]
    pub id: u64,
    /// The save here changed and couldn't go up yet.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub waiting: bool,
    /// A RomM version already kept aside because this Pocket's Continue state is newer play ([`Outcome::KeptAside`]):
    /// not downloaded and said again until RomM has another.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub aside: Option<String>,
    /// RomM's version being put in place here (its MD5, and whether it replaced a save played apart), noted before the
    /// write: a power cut in between finishes the write at the next start (the save history's journal), and the next
    /// sync still says what came ([`Outcome::Fetched`] / [`Outcome::KeptTheirs`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub installing: Option<(String, bool)>,
    /// The play time label of an upload that may not have reached RomM: (the uploaded bytes' MD5, when they were
    /// played). Owed from before the upload; put on RomM's version with those bytes when both sides agree on them.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label_due: Option<(String, u64)>,
    /// Bytes in flight, even when the clock is unset. An interrupted POST can
    /// be recognised on the next sync without relying on either clock.
    /// A second launch may send different bytes while the first POST is
    /// still pending. Keep both hashes until the server confirms its head.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub uploading: Vec<String>,
    /// RomM 5.5+ save channel UUID this agreed base belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub channel_id: Option<String>,
    /// RomM 5.5+ ROM file ID this agreed base belongs to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub rom_file_id: Option<u64>,
    /// RomM 5.5+ snapshot ID of this agreed base (alongside `id`, which is RomM's save row ID).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snapshot_id: Option<u64>,
    /// Every upload without an answer, one by one: the same bytes can be under way twice, and each can still arrive.
    /// [`Base::uploading`] has their MD5s.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub posts: Vec<Post>,
    /// RomM's id of the newest version that answered one of them. The same version answers no other.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub answered: Option<u64>,
    /// The agreed bytes are to go up again: RomM listed the game anew with another save on top, and ours was decided for.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub to_send: Option<String>,
    /// The save here was chosen over this version of RomM's, and isn't on RomM yet: another version there since is asked
    /// about, whatever the clocks say.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub chosen: bool,
    /// The player has to choose between the save here and RomM's. Until then nothing goes up or comes down.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub conflict: Option<Box<Conflict>>,
}

/// One upload that got no answer.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Post {
    pub md5: String,
    /// RomM's id of this Pocket when it was sent; pairing again can give it another. None: not known.
    #[serde(default)]
    pub device: Option<String>,
}

impl Base {
    /// The uploads without an answer, with those an older version noted by their MD5 alone.
    fn open_posts(&self) -> Vec<Post> {
        let mut posts = self.posts.clone();
        for md5 in &self.uploading {
            if posts.iter().all(|p| p.md5 != *md5) {
                posts.push(Post { md5: md5.clone(), device: None });
            }
        }
        posts
    }

    fn set_posts(&mut self, posts: Vec<Post>) {
        self.uploading.clear();
        for p in &posts {
            if !self.uploading.contains(&p.md5) {
                self.uploading.push(p.md5.clone());
            }
        }
        self.posts = posts;
    }

    /// Whether `md5` is to go up although it may be what both sides agreed on.
    fn owes(&self, md5: &str) -> bool {
        self.to_send.as_deref() == Some(md5) || self.uploading.iter().any(|m| m == md5)
    }
}

/// One version of RomM's, as it was when it was read.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Remote {
    pub save_id: u64,
    pub md5: String,
    pub size: u64,
    pub updated: u64,
    #[serde(default)]
    pub played: Option<u64>,
    #[serde(default)]
    pub device: Option<String>,
    /// RomM 5.5+: the snapshot, when this version is its channel's current one.
    #[serde(default)]
    pub snapshot_id: Option<u64>,
    #[serde(default)]
    pub channel_id: Option<String>,
    #[serde(default)]
    pub rom_file_id: Option<u64>,
}

impl Remote {
    fn of(s: &ServerSave, target: &SyncTarget) -> Remote {
        let (channel_id, rom_file_id, snapshot_id) = binding(target);
        Remote {
            save_id: s.id,
            md5: s.md5.clone().unwrap_or_default(),
            size: s.size,
            updated: s.updated,
            played: s.played,
            device: s.device.clone(),
            snapshot_id,
            channel_id,
            rom_file_id,
        }
    }

    fn save(&self) -> ServerSave {
        ServerSave { id: self.save_id, md5: Some(self.md5.clone()), size: self.size, updated: self.updated, device: self.device.clone(), played: self.played }
    }

    /// The same version at the same place: another snapshot with the same save is a newer word of RomM's.
    fn is(&self, other: &Remote) -> bool {
        (self.save_id, &self.md5, self.snapshot_id) == (other.save_id, &other.md5, other.snapshot_id)
    }
}

/// Why the player is asked.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Why {
    /// RomM's newest is an older upload of this Pocket that arrived late.
    LateUpload,
    /// Putting RomM's save in place ended, and what lies there is neither that save nor the one before.
    Unfinished,
    /// RomM has another save since the player chose the one here.
    Other,
}

/// Two saves of one game, and only the player can say which goes on ([`choice`]).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Conflict {
    pub why: Why,
    /// The version of RomM's to choose. Not the newest one when that is only this Pocket's own late upload.
    pub remote: Remote,
    /// RomM's newest version when this was asked: whatever is chosen builds on it.
    pub head: Remote,
    pub since: u64,
}

/// Identifies the launched ROM file so RomM 5.5+ save channels bind to that exact file when a ROM has multiple files.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct RomFileHint {
    pub file_id: Option<u64>,
    pub file_name: Option<String>,
    pub size: Option<u64>,
    pub md5: Option<String>,
}

/// What this Pocket keeps of its save syncs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Book {
    /// The switch on the RomM page; None: as the pairing allows (on for a pairing that may write saves).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub on: Option<bool>,
    /// RomM's game id → the last agreed version.
    #[serde(default)]
    pub games: BTreeMap<u64, Base>,
    /// When a sync last reached RomM (seconds since 1970; 0: never).
    #[serde(default)]
    pub synced_at: u64,
    /// The shelf told about the first save that synced.
    #[serde(default)]
    pub told: bool,
    /// Games on the card known to be RomM's (downloaded by this Pocket, or found to have RomM's MD5s): game id → the
    /// size and file time of every file of it as they were then ([`signature`]). A game changed since is checked again
    /// ([`is_romms_file`]).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub files: BTreeMap<u64, String>,
    /// Some: the book before this one couldn't be made out, and these are the games a sync settled since. Whether any other
    /// one had an open choice is not known ([`undecided`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settled: Option<BTreeSet<u64>>,
}

impl Book {
    pub fn path(data_dir: &Path) -> PathBuf {
        crate::romm::dir(data_dir).join(BOOK_FILE)
    }

    /// The book; an unreadable one is an empty one (it decides nothing: every save is then "played apart" once and
    /// both are kept).
    pub fn load(data_dir: &Path) -> Book {
        crate::romm_pairing::load_book(data_dir, &Self::path(data_dir))
    }

    /// Err: not certainly on the card.
    pub fn save(&self, data_dir: &Path) -> std::io::Result<()> {
        crate::fsutil::create_dir_all_checked(&crate::romm::dir(data_dir))?;
        let json = crate::romm_pairing::book_bytes(data_dir, self).map_err(std::io::Error::other)?;
        crate::fsutil::write_atomic_checked(&Self::path(data_dir), &json)
    }

    /// The book, to be changed and written back. One of another account or that can't be made out goes first, its open
    /// uploads noted ([`late`]). Err: the card doesn't answer, and writing an empty book over it would lose everything.
    fn open(data_dir: &Path) -> Result<Book, String> {
        let path = Self::path(data_dir);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::fresh(data_dir)),
            Err(e) => return Err(e.to_string()),
        };
        let read = serde_json::from_slice::<serde_json::Value>(&bytes).ok().filter(|v| !late::is_foreign(data_dir, v)).and_then(|v| serde_json::from_value(v).ok());
        if let Some(book) = read {
            return Ok(book);
        }
        late::retire_book(data_dir);
        if path.exists() {
            return Err("the save book can't be read".into());
        }
        Ok(Self::fresh(data_dir))
    }

    /// The book to begin with when there is none.
    fn fresh(data_dir: &Path) -> Book {
        Book { settled: late::has_damaged_book(data_dir).then(BTreeSet::new), ..Book::default() }
    }

    /// The choice that waits for the player.
    pub fn conflict(&self, rom_id: u64) -> Option<&Conflict> {
        self.games.get(&rom_id)?.conflict.as_deref()
    }

    /// Every game whose save waits for a choice.
    pub fn conflicts(&self) -> Vec<u64> {
        self.games.iter().filter(|(_, b)| b.conflict.is_some()).map(|(id, _)| *id).collect()
    }

    /// Saves that wait to go up.
    pub fn waiting(&self) -> Vec<u64> {
        self.games.iter().filter(|(_, b)| b.waiting).map(|(id, _)| *id).collect()
    }

    /// Games to sync again when RomM answers: saves that wait, and uploads whose play time label is still owed.
    pub fn to_retry(&self) -> Vec<u64> {
        self.games.iter().filter(|(_, b)| b.waiting || !b.uploading.is_empty() || b.label_due.is_some()).map(|(id, _)| *id).collect()
    }

    /// Whether RomM has another save kept aside under this Pocket's newer Continue state ([`Outcome::KeptAside`]).
    pub fn has_aside(&self, rom_id: u64) -> bool {
        self.games.get(&rom_id).is_some_and(|b| b.aside.is_some())
    }

    /// Whether RomM holds this game's current battery save (`save_word`, or [`crate::romm_states::NO_SAVE`] when the
    /// game has none): agreed, nothing waiting to go up, and no RomM save kept aside under a newer Continue state.
    pub fn save_on_romm(&self, rom_id: u64, save_word: &str) -> bool {
        let entry = self.games.get(&rom_id);
        if entry.is_some_and(|b| b.aside.is_some() || b.conflict.is_some()) {
            return false;
        }
        save_word == crate::romm_states::NO_SAVE || entry.is_some_and(|b| b.md5 == save_word && !b.waiting)
    }
}

/// Outcome as a manual single-game sync reports it: a save already kept aside under a newer Continue state stays
/// honest (`Outcome::KeptAside`) instead of claiming "Up to date" (`Outcome::Same`).
pub fn manual_outcome(o: Outcome, book: &Book, rom_id: u64) -> Outcome {
    if o == Outcome::Same && book.has_aside(rom_id) {
        Outcome::KeptAside
    } else {
        o
    }
}

/// Game files larger than this are not hashed to tell whether they are RomM's (disc images): their size decides.
pub const HASH_MAX: u64 = 1 << 30;

fn size_and_time(path: &Path) -> Option<(u64, u64)> {
    let m = std::fs::metadata(path).ok()?;
    Some((m.len(), file_time(&m)))
}

/// The size and file time of every file of a game, as one word: a game whose files changed has another.
pub fn signature(paths: &[&Path]) -> Option<String> {
    let mut out = String::new();
    for p in paths {
        let (len, time) = size_and_time(p)?;
        out.push_str(&format!("{len}:{time};"));
    }
    Some(out)
}

/// Cache format version for `Book::files` entries so signatures recorded under older archive matching rules
/// are invalidated cleanly after an upgrade.
const IDENTITY_VERSION: &str = "v2";

/// What is remembered of a game found to be RomM's: its files' sizes and times here, and RomM's MD5s of them (a game
/// RomM replaced under the same name is checked anew).
fn identity_base(files: &[GameFile]) -> Option<String> {
    let paths: Vec<&Path> = files.iter().map(|f| f.path.as_path()).collect();
    let mut sig = signature(&paths)?;
    for f in files {
        sig.push_str(&format!("|{}", f.md5.as_deref().unwrap_or("-")));
    }
    Some(sig)
}

fn normalized_exts(wanted: &[&str]) -> Vec<String> {
    let mut exts: Vec<String> = wanted
        .iter()
        .map(|e| e.trim_start_matches('.').to_ascii_lowercase())
        .filter(|e| !e.is_empty() && !matches!(e.as_str(), "zip" | "7z" | "rar"))
        .collect();
    exts.sort();
    exts.dedup();
    exts
}

fn identity_downloaded(files: &[GameFile]) -> Option<String> {
    Some(format!("{IDENTITY_VERSION}:dl:{}", identity_base(files)?))
}

fn identity_verified(files: &[GameFile], exts: &[String]) -> Option<String> {
    Some(format!("{IDENTITY_VERSION}:ext={}:{}", exts.join(","), identity_base(files)?))
}

/// Remembers that the game whose files are `files` (start file first) is RomM's game `rom_id` (just downloaded), once
/// what landed is what RomM lists: every file RomM gave an MD5 for (up to [`HASH_MAX`]) must have it. An archive is the
/// exception: RomM's MD5 of a zipped game is of what is inside, so the download it came from is the proof. False (and
/// nothing noted, so the game keeps its own saves) when a file differs.
pub fn note_romms_file(data_dir: &Path, rom_id: u64, files: &[GameFile]) -> bool {
    for f in files {
        let Some(m) = f.md5.as_deref() else { continue };
        let Some((len, _)) = size_and_time(&f.path) else { return false };
        if len > HASH_MAX || is_archive(&f.path) {
            continue;
        }
        if !hash_file(&f.path).is_some_and(|h| h.eq_ignore_ascii_case(m)) {
            return false;
        }
    }
    let Some(sig) = identity_downloaded(files) else { return false };
    update_book(data_dir, |b| {
        b.files.insert(rom_id, sig);
    });
    true
}

/// A file RomM hashes by its contents rather than as it is (a zipped game).
fn is_archive(path: &Path) -> bool {
    path.extension().and_then(|e| e.to_str()).is_some_and(|e| ["zip", "7z", "rar"].iter().any(|a| e.eq_ignore_ascii_case(a)))
}

/// RomM's MD5s of a game's files by file name, as [`crate::romm::download_installed`] binds its parts to them.
pub fn md5s_by_name(files: &[GameFile]) -> Vec<(String, String)> {
    files.iter().filter_map(|f| Some((f.path.file_name()?.to_str()?.to_string(), f.md5.clone()?))).collect()
}

/// One file of a game as RomM lists it: where it is here, its size and MD5 there.
pub struct GameFile {
    pub path: PathBuf,
    pub size: Option<u64>,
    pub md5: Option<String>,
}

/// Whether the game on the card is RomM's game `rom_id`: downloaded here (its files noted then), or every
/// file of it with RomM's size and MD5 (checked once per change of any of its files, then remembered; a file over
/// [`HASH_MAX`], or a list read before 0.9 without MD5s, goes by its size). For a `.zip` or `.7z`, where RomM's MD5
/// may be of the ROM inside rather than the outer archive, only the single ROM entry that game launch selects for
/// `wanted_exts` is streamed and hashed within [`HASH_MAX`].
/// Another build with the same names (a translation, a patched disc) keeps its own save.
pub fn is_romms_file(data_dir: &Path, rom_id: u64, files: &[GameFile], wanted_exts: &[&str]) -> bool {
    let Some(start) = files.first() else { return false };
    if !start.path.exists() {
        return true;
    }
    let exts = normalized_exts(wanted_exts);
    let Some(dl_sig) = identity_downloaded(files) else { return false };
    let Some(sig) = identity_verified(files, &exts) else { return false };
    if Book::load(data_dir).files.get(&rom_id).is_some_and(|c| c == &dl_sig || c == &sig) {
        return true;
    }
    let ext_refs: Vec<&str> = exts.iter().map(String::as_str).collect();
    let mut hashed = false;
    for f in files {
        let Some((len, _)) = size_and_time(&f.path) else { return false };
        let archive = is_archive(&f.path);
        let size_ok = f.size.is_none_or(|s| s == len);
        if let Some(m) = f.md5.as_deref().filter(|_| len <= HASH_MAX) {
            let outer_ok = size_ok && hash_file(&f.path).is_some_and(|h| h.eq_ignore_ascii_case(m));
            let inner_ok = !outer_ok && archive && matches_archive_md5(&f.path, &ext_refs, m);
            if !outer_ok && !inner_ok {
                return false;
            }
            hashed = true;
        } else if !size_ok {
            return false;
        }
    }
    if hashed {
        update_book(data_dir, |b| {
            b.files.insert(rom_id, sig);
        });
    }
    true
}

/// The MD5 of a file, read in pieces (a disc image is never all in memory).
fn hash_file(path: &Path) -> Option<String> {
    crate::md5::file_hex(path).ok()
}

/// Whether the single ROM entry selected for `wanted_exts` inside a `.zip` or `.7z` archive has MD5 `want`
/// (case-insensitive), streamed in fixed buffers within [`HASH_MAX`].
fn matches_archive_md5(path: &Path, wanted_exts: &[&str], want: &str) -> bool {
    crate::archive::selected_entry_matches(
        path,
        wanted_exts,
        HASH_MAX,
        crate::md5::Md5::default,
        |m, chunk| m.update(chunk),
        |m| m.finish_hex().eq_ignore_ascii_case(want),
    )
}

/// Where a game that started leaves its mark until the sync after it ran (`<data>/romm/played/<id>`).
const PLAYED_DIR: &str = "played";

/// A RomM game starts: marked, so its save is synced at the next chance even when the way out of the game skipped the
/// sync after it (powered off from the game, Cartridge mode's Quit). A file of its own, not the book: the start never
/// waits for a sync. A replacement of its save that an ended program left is finished or taken back first, so the game
/// starts on one whole save and never on a Continue of the other.
pub fn mark_played(data_dir: &Path, rom_id: u64) {
    op::settle_before_start(data_dir, rom_id);
    let dir = crate::romm::dir(data_dir).join(PLAYED_DIR);
    if std::fs::create_dir_all(&dir).is_ok() {
        let _ = crate::fsutil::write_atomic(&dir.join(rom_id.to_string()), b"");
    }
}

/// The sync after the game ran: the mark goes.
pub fn clear_played(data_dir: &Path, rom_id: u64) {
    let _ = std::fs::remove_file(crate::romm::dir(data_dir).join(PLAYED_DIR).join(rom_id.to_string()));
}

/// Games marked as started and not synced after.
pub fn played_marks(data_dir: &Path) -> Vec<u64> {
    std::fs::read_dir(crate::romm::dir(data_dir).join(PLAYED_DIR))
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| e.file_name().to_str()?.parse().ok())
        .collect()
}

/// Whether saves sync: the pairing may write them, and the switch isn't off.
pub fn enabled(account: &crate::romm::Account, book: &Book) -> bool {
    account.saves && book.on != Some(false)
}

/// Changes the book between syncs (the switch, the shelf's first word), never in the middle of one: a sync that saved
/// its book after this would undo it otherwise. The book as it is then.
pub fn update_book(data_dir: &Path, f: impl FnOnce(&mut Book)) -> Book {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let opened = Book::open(data_dir);
    let sure = opened.is_ok();
    let mut book = opened.unwrap_or_default();
    f(&mut book);
    if sure {
        let _ = book.save(data_dir);
    }
    book
}

/// Whether the save of game `rom_id` waits for the player's choice, or its replacement isn't finished: no Continue goes
/// up or comes down for it then. A book that can't be read may say so: that is a yes, also once it was laid aside, until a
/// sync of this game has settled it.
pub(crate) fn undecided(data_dir: &Path, rom_id: u64) -> bool {
    if op::is_open(data_dir, rom_id) {
        return true;
    }
    let bytes = match std::fs::read(Book::path(data_dir)) {
        Ok(bytes) => bytes,
        Err(e) => return e.kind() != std::io::ErrorKind::NotFound || late::has_damaged_book(data_dir),
    };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else { return true };
    if late::is_foreign(data_dir, &value) {
        return false;
    }
    serde_json::from_value::<Book>(value).map_or(true, |book| book.conflict(rom_id).is_some() || book.settled.is_some_and(|s| !s.contains(&rom_id)))
}

/// Unpaired: the book goes with the account (another server's versions mean nothing). Uploads without an answer stay
/// noted: they can still arrive when the same account is paired again.
pub fn forget(data_dir: &Path) {
    let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    forget_locked(data_dir, &one);
}

pub(crate) fn forget_locked(data_dir: &Path, _one: &std::sync::MutexGuard<'_, ()>) {
    late::retire_book(data_dir);
    let _ = std::fs::remove_dir_all(crate::romm::dir(data_dir).join(WORK_DIR));
    let _ = std::fs::remove_dir_all(crate::romm::dir(data_dir).join(PLAYED_DIR));
}

// ---- RomM's side --------------------------------------------------------------------------------------------------

/// RomM's newest save of a game in [`SLOT`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerSave {
    pub id: u64,
    /// Its MD5 (None: a server that doesn't say).
    pub md5: Option<String>,
    /// Bytes (0: RomM doesn't say; the MD5 alone then proves the download whole).
    pub size: u64,
    /// When it was saved there (seconds since 1970).
    pub updated: u64,
    /// RomM's id of the device it came from.
    pub device: Option<String>,
    /// When it was played, as the Pocket that uploaded it labelled it ([`PLAYED`]); RomM's own time is when it arrived.
    pub played: Option<u64>,
}

impl ServerSave {
    /// When this save was played, as well as anyone can say: the uploading Pocket's label, else when RomM got it.
    pub fn time(&self) -> u64 {
        self.played.unwrap_or(self.updated)
    }
}

/// The label pocket-ui puts on a save it uploads: when it was played (`PLAYED 2026-12-04T10:00:00Z`). RomM's own time is
/// the upload's, which comes long after the play for a Pocket that was offline.
pub const PLAYED: &str = "pocket-ui played ";

pub(crate) fn iso_utc(t: u64) -> String {
    let (y, m, d) = crate::civil_date::civil((t / 86_400) as i64);
    let s = t % 86_400;
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}Z", s / 3600, s / 60 % 60, s % 60)
}

#[derive(Deserialize)]
struct SaveJson {
    id: u64,
    #[serde(default)]
    file_size_bytes: Option<u64>,
    #[serde(default)]
    updated_at: Option<String>,
    #[serde(default)]
    content_hash: Option<String>,
    #[serde(default)]
    slot: Option<String>,
    #[serde(default)]
    channel_id: Option<String>,
    #[serde(default)]
    origin_device_id: Option<String>,
    #[serde(default)]
    missing_from_fs: Option<bool>,
    #[serde(default)]
    labels: Option<Vec<Option<String>>>,
}

#[derive(Deserialize)]
struct RomDetailFileJson {
    id: u64,
    #[serde(default)]
    file_name: String,
    #[serde(default)]
    file_size_bytes: Option<u64>,
    #[serde(default)]
    md5_hash: Option<String>,
    #[serde(default)]
    missing_from_fs: Option<bool>,
    #[serde(default)]
    category: Option<String>,
}

#[derive(Deserialize)]
struct ChannelJson {
    id: String,
    label: String,
    is_own: bool,
    #[serde(default)]
    is_hardcore: bool,
    #[serde(default)]
    rom_file_id: Option<u64>,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    current_snapshot_id: Option<u64>,
    #[serde(default)]
    current: Option<SnapshotJson>,
}

#[derive(Deserialize)]
struct SnapshotJson {
    id: u64,
    #[serde(default)]
    created_at: Option<String>,
    #[serde(default)]
    is_hardcore: bool,
    #[serde(default)]
    device: Option<SnapshotDeviceJson>,
    #[serde(default)]
    save: Option<SnapshotSaveJson>,
    #[serde(default)]
    states: Option<serde_json::Value>,
}

#[derive(Deserialize)]
struct SnapshotDeviceJson {
    #[serde(default)]
    id: Option<String>,
    #[serde(default)]
    name: Option<String>,
}

#[derive(Deserialize)]
struct SnapshotSaveJson {
    id: u64,
    #[serde(default)]
    file_size_bytes: Option<u64>,
    #[serde(default)]
    content_hash: Option<String>,
    #[serde(default)]
    shape: Option<String>,
    #[serde(default)]
    format: Option<String>,
}

struct RomDetail {
    channels: Vec<ChannelJson>,
    channel_file_id: Option<u64>,
    files: Vec<RomDetailFileJson>,
    is_physical: bool,
    user_id: Option<u64>,
}

enum RomDetailState {
    /// Confirmed RomM 5.5+ detail response with validated `user_channels`.
    Channels(RomDetail),
    /// Confirmed legacy RomM server (<= 5.4, HTTP 200 JSON without `user_channels`) with no channel hints.
    Legacy,
}

/// How this game syncs on RomM for one run.
#[derive(Clone, Debug, PartialEq, Eq)]
enum SyncTarget {
    /// Confirmed RomM 5.5+ save channel using atomic native `POST /api/snapshots`.
    Channel {
        /// Existing channel UUID (None only when creating the first `default` channel on an empty RomM 5.5 target).
        channel_id: Option<String>,
        /// Target ROM file ID for `POST /api/snapshots` (None only for `is_physical == true` games).
        rom_file_id: Option<u64>,
        /// True for physical games (manifest uses `rom_id` instead of `rom_file_id`).
        is_physical: bool,
        /// Exact `current` snapshot ID read during comparison (sent as `expected_current_id` & `parent_snapshot_id`).
        expected_current_id: Option<u64>,
        /// Whether the channel is currently in Hardcore mode.
        is_hardcore: bool,
        /// Signed-in RomM user ID when already reported in `GET /api/roms/{id}` (`rom_user.user_id > 0`).
        user_id: Option<u64>,
        /// Channel UUIDs already listed on this ROM (so a deterministic UUID never collides with a renamed channel).
        existing_channel_ids: Vec<String>,
        /// A physical game, or a ROM with exactly one active game file: every save this Pocket agreed on for the game
        /// is of this same file, whatever channel or file ID RomM gave it then (see `Run::apart`).
        one_game_file: bool,
    },
    /// Proven legacy RomM server (<= 5.4, confirmed HTTP 200 `GET /api/roms/{id}` without `user_channels`).
    Legacy {
        upload_slot: &'static str,
    },
}

enum SlotProblem {
    /// Confirmed channel's current snapshot is missing on disk, empty, has no save/checksum, or uses an incompatible format.
    UnusableCurrent(String),
}

/// Extra server-side save state observed during a sync that did not transfer automatically.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum UnsyncedSaves {
    #[default]
    None,
    /// RomM has saves for this game (unslotted uploads or another slot/channel), but none in the default sync slot/channel.
    OutsideDefault,
    /// RomM's default channel head is unchanged, while a newer legacy slot save sits outside the channel current.
    OtherEmulatorOnRomm,
}

/// Result of a single-game save sync, carrying both the transfer outcome and any unsynced saves noticed on RomM.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SyncReport {
    pub outcome: Outcome,
    pub unsynced: UnsyncedSaves,
}

struct SlotState {
    save: Option<ServerSave>,
    /// Human device name already provided by RomM 5.5's channel response (fallback if `/api/devices/{id}` is absent).
    device_name_hint: Option<String>,
    /// Whether a skipped 0-byte or `missing_from_fs` ghost row sits on top of the active slot/channel.
    skipped_on_top: bool,
    /// Whether more than one own `default` channel exists for the same resolved target file / physical game.
    duplicate_default_channel: bool,
    /// Unsynced saves seen on RomM outside the active sync head (for honest UI reporting).
    unsynced: UnsyncedSaves,
    target: SyncTarget,
    problem: Option<SlotProblem>,
}

fn parse_md5(hash: Option<String>) -> Option<String> {
    hash.filter(|h| h.len() == 32 && h.bytes().all(|b| b.is_ascii_hexdigit())).map(|h| h.to_ascii_lowercase())
}

fn played_label(labels: &Option<Vec<Option<String>>>) -> Option<u64> {
    labels.iter().flatten().flatten().find_map(|l| l.strip_prefix(PLAYED)).and_then(parse_time)
}

fn short_device_name(name: &str) -> Option<String> {
    let name = name.trim();
    let short = name.strip_prefix("pocket-ui (").and_then(|n| n.strip_suffix(')')).unwrap_or(name);
    (!short.is_empty() && short.chars().count() <= 48).then(|| short.to_string())
}

/// Queries `GET /api/roms/{rom_id}` and explicitly distinguishes a confirmed RomM 5.5+ channel response,
/// a confirmed legacy server (HTTP 200 JSON without `user_channels` and no channel hints), and errors (including 404).
fn query_rom_detail(
    net: &dyn Net,
    server: &str,
    token: &str,
    rom_id: u64,
    contradicts_legacy: bool,
) -> Result<RomDetailState, Failure> {
    let a = net.call("GET", &api(server, &format!("/api/roms/{rom_id}")), Some(token), None);
    if let Some(f) = a.failure() {
        return Err(f);
    }
    if a.status != 200 {
        return Err(Failure::NotRomm);
    }
    let val: serde_json::Value = serde_json::from_slice(&a.body).map_err(|_| Failure::NotRomm)?;
    let Some(obj) = val.as_object() else {
        return Err(Failure::NotRomm);
    };
    if obj.get("id").and_then(|v| v.as_u64()) != Some(rom_id) {
        return Err(Failure::NotRomm);
    }
    let Some(raw_channels) = obj.get("user_channels") else {
        if contradicts_legacy {
            return Err(Failure::NotRomm);
        }
        return Ok(RomDetailState::Legacy);
    };
    let Some(arr) = raw_channels.as_array() else {
        return Err(Failure::NotRomm);
    };
    let mut channels = Vec::with_capacity(arr.len());
    for item in arr {
        let Some(ch_obj) = item.as_object() else {
            return Err(Failure::NotRomm);
        };
        let ch: ChannelJson = serde_json::from_value(item.clone()).map_err(|_| Failure::NotRomm)?;
        if ch.id.trim().is_empty() {
            return Err(Failure::NotRomm);
        }
        match (ch.current_snapshot_id, &ch.current) {
            (Some(cid), Some(snap)) if cid > 0 && snap.id == cid => {}
            (Some(_), _) => return Err(Failure::NotRomm),
            (None, Some(_)) if ch_obj.get("current_snapshot_id") == Some(&serde_json::Value::Null) => {
                return Err(Failure::NotRomm);
            }
            (None, Some(snap)) if snap.id == 0 => return Err(Failure::NotRomm),
            (None, _) => {}
        }
        channels.push(ch);
    }
    let channel_file_id = match obj.get("channel_file_id") {
        None | Some(serde_json::Value::Null) => None,
        Some(v) => match v.as_u64().filter(|&id| id > 0) {
            Some(id) => Some(id),
            None => return Err(Failure::NotRomm),
        },
    };
    let is_physical = match obj.get("is_physical") {
        None | Some(serde_json::Value::Null) => false,
        Some(v) => v.as_bool().ok_or(Failure::NotRomm)?,
    };
    let user_id = obj
        .get("rom_user")
        .and_then(|ru| ru.as_object())
        .and_then(|ru| ru.get("user_id"))
        .and_then(|v| v.as_i64())
        .filter(|&id| id > 0)
        .map(|id| id as u64);
    let files = match obj.get("files") {
        None | Some(serde_json::Value::Null) => Vec::new(),
        Some(v) => {
            let farr = v.as_array().ok_or(Failure::NotRomm)?;
            let mut parsed = Vec::with_capacity(farr.len());
            for f in farr {
                parsed.push(serde_json::from_value::<RomDetailFileJson>(f.clone()).map_err(|_| Failure::NotRomm)?);
            }
            parsed
        }
    };
    Ok(RomDetailState::Channels(RomDetail { channels, channel_file_id, files, is_physical, user_id }))
}

/// Resolves the signed-in user's numeric RomM ID via `GET /api/users/me` so deterministic first-channel UUIDs stay
/// isolated per user on multi-user servers. Returns `Ok(None)` when `me.read` is not granted (403/404).
fn query_current_user_id(net: &dyn Net, server: &str, token: &str) -> Result<Option<u64>, Failure> {
    let a = net.call("GET", &api(server, "/api/users/me"), Some(token), None);
    if matches!(a.status, 403 | 404) {
        return Ok(None);
    }
    if let Some(f) = a.failure() {
        return Err(f);
    }
    if a.status != 200 {
        return Ok(None);
    }
    let uid = serde_json::from_slice::<serde_json::Value>(&a.body)
        .ok()
        .and_then(|v| v.get("id").and_then(|id| id.as_i64()))
        .filter(|&id| id > 0)
        .map(|id| id as u64);
    Ok(uid)
}

/// Deterministic RFC 9562 UUIDv8 for a user's `default` RomM 5.5+ channel on a given ROM file (or physical game).
/// Scoped by `user_id` so different users on the same RomM server never collide on the global `channels.id` primary
/// key, and independent of server URL so LAN and WAN clients talking to the same server derive the exact same UUID.
fn deterministic_default_channel_id(user_id: u64, rom_id: u64, rom_file_id: Option<u64>, is_physical: bool) -> String {
    use sha2::Digest;
    let key = if is_physical {
        format!("pocket-ui:romm:v1:channel:default:user={user_id}:physical={rom_id}")
    } else {
        let fid = rom_file_id.expect("non-physical channel requires rom_file_id");
        format!("pocket-ui:romm:v1:channel:default:user={user_id}:file={fid}")
    };
    let digest = sha2::Sha256::digest(key.as_bytes());
    let mut b = [0u8; 16];
    b.copy_from_slice(&digest[..16]);
    b[6] = (b[6] & 0x0f) | 0x80; // UUID version 8 (RFC 9562)
    b[8] = (b[8] & 0x3f) | 0x80; // RFC 4122 / 9562 variant
    format!(
        "{:02x}{:02x}{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}-{:02x}{:02x}{:02x}{:02x}{:02x}{:02x}",
        b[0], b[1], b[2], b[3], b[4], b[5], b[6], b[7], b[8], b[9], b[10], b[11], b[12], b[13], b[14], b[15]
    )
}

/// Deterministically picks one canonical `default` channel among duplicate own `default` channels on the same resolved
/// ROM file / physical game so sync never deadlocks permanently after an external first-upload race. Prefers a
/// populated channel over an empty stub, then the earliest `created_at` (matching RomM's `channel_for_slot` ordering),
/// breaking ties by lowercase UUID.
fn select_canonical_default<'a>(matched: &[&'a ChannelJson]) -> Option<&'a ChannelJson> {
    matched.iter().copied().min_by(|a, b| {
        let key = |c: &ChannelJson| {
            let empty = c.current.is_none();
            let created_key = match c.created_at.as_deref().and_then(parse_time_micros) {
                Some((s, us)) => (0u8, s, us),
                None => (1u8, u64::MAX, u32::MAX),
            };
            (empty, created_key, c.id.to_ascii_lowercase())
        };
        key(a).cmp(&key(b))
    })
}

/// Active game files on disk (matching RomM 5.5's `channel_files`: category is missing or `game`).
/// Non-game attachments such as patches, manuals, soundtracks, or DLC stay out of channel file matching.
fn active_game_files(detail: &RomDetail) -> Vec<&RomDetailFileJson> {
    detail.files.iter().filter(|f| f.id > 0 && f.missing_from_fs != Some(true) && is_game_file(f)).collect()
}

fn is_game_file(f: &RomDetailFileJson) -> bool {
    f.category.as_deref().is_none_or(|c| c.eq_ignore_ascii_case("game"))
}

/// Whether file `id` may be the target of a save channel: never a file RomM lists as a non-game attachment, and one of
/// the active game files whenever RomM lists any (the same filter for the launched file's hint and `channel_file_id`).
fn may_target_file(detail: &RomDetail, active_files: &[&RomDetailFileJson], id: u64) -> bool {
    id > 0
        && !detail.files.iter().any(|f| f.id == id && !is_game_file(f))
        && (active_files.is_empty() || active_files.iter().any(|f| f.id == id))
}

/// Whether own channel `c` is about the same game file as `target_file_id` (any channel of a physical game; on a ROM
/// of several files, only the target file's channels and unlinked ones, never another disc's).
fn same_target_channel(detail: &RomDetail, c: &ChannelJson, target_file_id: Option<u64>) -> bool {
    if detail.is_physical {
        return true;
    }
    match (c.rom_file_id, target_file_id) {
        (None, _) => true,
        (Some(a), Some(b)) => a == b,
        (Some(_), None) => active_game_files(detail).len() <= 1,
    }
}

/// Resolves the target ROM file ID from the launched file hint first, then RomM's explicit `channel_file_id`,
/// then a sole active game file in the ROM's file list. Returns `Err(Failure::NotRomm)` on ambiguity or mismatch.
fn resolve_target_file_id(detail: &RomDetail, hint: Option<&RomFileHint>) -> Result<Option<u64>, Failure> {
    if detail.is_physical {
        return Ok(None);
    }
    let active_files = active_game_files(detail);
    if let Some(h) = hint {
        if let Some(fid) = h.file_id.filter(|&id| id > 0) {
            if may_target_file(detail, &active_files, fid) {
                return Ok(Some(fid));
            }
        }
        if !active_files.is_empty() {
            if let Some(name) = h.file_name.as_deref().filter(|n| !n.is_empty()) {
                // The exact name first; names differing only in letter case only when no file has it exactly (several
                // such files stay ambiguous below).
                let mut by_name: Vec<&RomDetailFileJson> = active_files.iter().copied().filter(|f| f.file_name == name).collect();
                if by_name.is_empty() {
                    by_name = active_files.iter().copied().filter(|f| f.file_name.eq_ignore_ascii_case(name)).collect();
                }
                if let Some(md5) = h.md5.as_deref() {
                    let by_md5: Vec<&RomDetailFileJson> = by_name
                        .iter()
                        .copied()
                        .filter(|f| f.md5_hash.as_deref().is_none_or(|m| m.eq_ignore_ascii_case(md5)))
                        .collect();
                    if !by_md5.is_empty() {
                        by_name = by_md5;
                    }
                }
                if let Some(size) = h.size {
                    let by_size: Vec<&RomDetailFileJson> = by_name
                        .iter()
                        .copied()
                        .filter(|f| f.file_size_bytes.is_none_or(|s| s == size))
                        .collect();
                    if !by_size.is_empty() {
                        by_name = by_size;
                    }
                }
                match by_name.len() {
                    1 => return Ok(Some(by_name[0].id)),
                    n if n > 1 => return Err(Failure::NotRomm),
                    _ if active_files.len() > 1 => return Err(Failure::NotRomm),
                    _ => {}
                }
            }
            if h.file_id.is_some() {
                return Err(Failure::NotRomm);
            }
        }
    }
    if let Some(cfid) = detail.channel_file_id.filter(|&id| may_target_file(detail, &active_files, id)) {
        return Ok(Some(cfid));
    }
    if active_files.len() == 1 {
        return Ok(Some(active_files[0].id));
    }
    Ok(None)
}

/// Resolves the caller's own `default` channel for `target_file_id` (or physical game), preferring exact
/// `rom_file_id` matches and allowing a sole unlinked (`rom_file_id: None`) `default` channel only on a ROM with exactly
/// one active game file (after a server rescan or rehash). On a ROM of several game files whose target file is unknown,
/// no channel is chosen at all (`Failure::NotRomm`): another disc's channel never stands in for the launched one.
fn select_own_default_channel<'a>(
    detail: &'a RomDetail,
    target_file_id: Option<u64>,
) -> Result<(Option<&'a ChannelJson>, bool), Failure> {
    let own_defaults: Vec<&ChannelJson> = detail
        .channels
        .iter()
        .filter(|c| c.is_own && c.label.eq_ignore_ascii_case(DEFAULT_SLOT))
        .collect();
    if detail.is_physical {
        return Ok((select_canonical_default(&own_defaults), own_defaults.len() > 1));
    }
    if let Some(tfid) = target_file_id {
        let exact: Vec<&ChannelJson> = own_defaults.iter().copied().filter(|c| c.rom_file_id == Some(tfid)).collect();
        if !exact.is_empty() {
            return Ok((select_canonical_default(&exact), exact.len() > 1));
        }
        let unlinked: Vec<&ChannelJson> = own_defaults.iter().copied().filter(|c| c.rom_file_id.is_none()).collect();
        let active = active_game_files(detail);
        if unlinked.len() == 1 && active.len() == 1 && active[0].id == tfid {
            return Ok((Some(unlinked[0]), false));
        }
        if !unlinked.is_empty() {
            return Err(Failure::NotRomm);
        }
        return Ok((None, false));
    }
    let active = active_game_files(detail);
    if active.len() > 1 || own_defaults.len() > 1 || (active.is_empty() && !own_defaults.is_empty()) {
        return Err(Failure::NotRomm);
    }
    Ok((own_defaults.first().copied(), false))
}

fn has_usable_save_row(r: &SaveJson) -> bool {
    r.missing_from_fs != Some(true) && r.file_size_bytes != Some(0)
}

/// Whether another own channel of the same game file (another label, or an unlinked one; never another disc's) holds a
/// usable save other than `head_md5`, the save this sync works with: then RomM has a save this sync doesn't reach, and
/// the sync never says "Up to date", even when its own save matches.
fn other_own_channel_save(detail: &RomDetail, skip_channel_id: Option<&str>, target_file_id: Option<u64>, head_md5: Option<&str>) -> bool {
    detail.channels.iter().any(|c| {
        c.is_own
            && skip_channel_id.is_none_or(|skip| !c.id.eq_ignore_ascii_case(skip))
            && same_target_channel(detail, c, target_file_id)
            && c.current.as_ref().and_then(|s| s.save.as_ref()).is_some_and(|sv| {
                sv.id > 0
                    && sv.file_size_bytes != Some(0)
                    && head_md5.is_none_or(|h| parse_md5(sv.content_hash.clone()).as_deref() != Some(h))
            })
    })
}

/// Saves on RomM this sync can't reach, beside what the chosen head already said (`st.unsynced`): another own channel
/// of the same file with a different save, or (with no save at the head) any usable save row at all.
fn note_unreached(st: &mut SlotState, detail: &RomDetail, list: &[SaveJson], chosen_id: Option<&str>, target_file_id: Option<u64>) {
    if st.problem.is_some() || st.unsynced != UnsyncedSaves::None {
        return;
    }
    let head_md5 = st.save.as_ref().and_then(|s| s.md5.clone());
    let other_channel = other_own_channel_save(detail, chosen_id, target_file_id, head_md5.as_deref());
    // A row of another disc's channel is that disc's save, not one this sync misses.
    let reachable_row = |r: &SaveJson| {
        has_usable_save_row(r)
            && r.channel_id.as_deref().is_none_or(|cid| {
                detail.channels.iter().find(|c| c.id.eq_ignore_ascii_case(cid)).is_none_or(|c| same_target_channel(detail, c, target_file_id))
            })
    };
    if other_channel || (st.save.is_none() && list.iter().any(reachable_row)) {
        st.unsynced = UnsyncedSaves::OutsideDefault;
    }
}

fn validate_channel_current(
    ch: &ChannelJson,
    snap: &SnapshotJson,
    list: &[SaveJson],
    target_file_id: Option<u64>,
    is_physical: bool,
    one_game_file: bool,
    user_id: Option<u64>,
    duplicate_default_channel: bool,
) -> SlotState {
    let target = SyncTarget::Channel {
        channel_id: Some(ch.id.clone()),
        rom_file_id: ch.rom_file_id.or(target_file_id),
        is_physical,
        expected_current_id: Some(snap.id),
        is_hardcore: ch.is_hardcore || snap.is_hardcore,
        user_id,
        existing_channel_ids: Vec::new(),
        one_game_file,
    };
    // A RomM 5.5+ snapshot can legitimately hold states without a battery save yet (e.g. browser play before saving
    // in-game). Treat it as no battery save while keeping `expected_current_id` so uploads build on it cleanly.
    let Some(cs) = &snap.save else {
        let held_out = list.iter().any(|s| {
            is_active_slot(s.slot.as_deref())
                && has_usable_save_row(s)
                && s.channel_id.as_deref().is_none_or(|cid| cid.eq_ignore_ascii_case(&ch.id))
        });
        return SlotState {
            save: None,
            device_name_hint: None,
            skipped_on_top: false,
            duplicate_default_channel,
            unsynced: if held_out { UnsyncedSaves::OtherEmulatorOnRomm } else { UnsyncedSaves::None },
            target,
            problem: None,
        };
    };
    if cs.id == 0 {
        return SlotState {
            save: None,
            device_name_hint: None,
            skipped_on_top: false,
            duplicate_default_channel,
            unsynced: UnsyncedSaves::None,
            target,
            problem: Some(SlotProblem::UnusableCurrent("RomM's current save snapshot has an invalid save id".into())),
        };
    }
    let matched = list.iter().find(|r| r.id == cs.id);
    if matched.is_some_and(|r| r.missing_from_fs == Some(true)) {
        return SlotState {
            save: None,
            device_name_hint: None,
            skipped_on_top: true,
            duplicate_default_channel,
            unsynced: UnsyncedSaves::None,
            target,
            problem: Some(SlotProblem::UnusableCurrent("RomM's current save file is missing on the server".into())),
        };
    }
    if cs.file_size_bytes == Some(0) || matched.is_some_and(|r| r.file_size_bytes == Some(0)) {
        return SlotState {
            save: None,
            device_name_hint: None,
            skipped_on_top: true,
            duplicate_default_channel,
            unsynced: UnsyncedSaves::None,
            target,
            problem: Some(SlotProblem::UnusableCurrent("RomM's current save is empty".into())),
        };
    }
    // Only single-file native saves can be written directly as a raw battery save.
    let raw_single = cs.format.as_deref().is_none_or(|f| f.eq_ignore_ascii_case("native"))
        && cs.shape.as_deref().is_none_or(|sh| sh.eq_ignore_ascii_case("SINGLE"));
    if !raw_single {
        return SlotState {
            save: None,
            device_name_hint: None,
            skipped_on_top: false,
            duplicate_default_channel,
            unsynced: UnsyncedSaves::None,
            target,
            problem: Some(SlotProblem::UnusableCurrent("RomM's current save uses a format this Pocket can't install directly".into())),
        };
    }
    let md5 = parse_md5(cs.content_hash.clone().or_else(|| matched.and_then(|r| r.content_hash.clone())));
    if md5.is_none() {
        return SlotState {
            save: None,
            device_name_hint: None,
            skipped_on_top: false,
            duplicate_default_channel,
            unsynced: UnsyncedSaves::None,
            target,
            problem: Some(SlotProblem::UnusableCurrent("RomM gives no checksum for this save".into())),
        };
    }
    let snap_time = snap.created_at.as_deref().and_then(parse_time).unwrap_or(0);
    let row_time = matched.and_then(|r| r.updated_at.as_deref()).and_then(parse_time).unwrap_or(0);
    let updated = snap_time.max(row_time);
    let size = cs.file_size_bytes.or_else(|| matched.and_then(|r| r.file_size_bytes)).unwrap_or(0);
    let device = matched
        .and_then(|r| r.origin_device_id.clone())
        .filter(|d| !d.is_empty())
        .or_else(|| snap.device.as_ref().and_then(|d| d.id.clone()).filter(|d| !d.is_empty()));
    let played = matched.and_then(|r| played_label(&r.labels));
    let device_name_hint = snap.device.as_ref().and_then(|d| d.name.as_deref()).and_then(short_device_name);
    // A newer save row outside the head, in any slot (another emulator's upload has its own slot or none).
    let newer_held_out = list.iter().any(|s| {
        has_usable_save_row(s)
            && s.id != cs.id
            && parse_md5(s.content_hash.clone()).as_deref() != md5.as_deref()
            && s.updated_at.as_deref().and_then(parse_time).unwrap_or(0) > updated
            && s.channel_id.as_deref().is_none_or(|cid| cid.eq_ignore_ascii_case(&ch.id))
    });
    SlotState {
        save: Some(ServerSave { id: cs.id, md5, size, updated, device, played }),
        device_name_hint,
        skipped_on_top: false,
        duplicate_default_channel,
        unsynced: if newer_held_out { UnsyncedSaves::OtherEmulatorOnRomm } else { UnsyncedSaves::None },
        target,
        problem: None,
    }
}

fn select_legacy_rows(rows: &[&SaveJson]) -> SlotState {
    let mut valid: Option<ServerSave> = None;
    let mut skipped: Vec<(u64, u64)> = Vec::new();
    let mut saw_default_slot = false;
    let mut outside: Vec<&SaveJson> = Vec::new();
    for s in rows {
        if !is_active_slot(s.slot.as_deref()) {
            if has_usable_save_row(s) {
                outside.push(s);
            }
            continue;
        }
        if s.slot.as_deref().is_some_and(|sl| sl.eq_ignore_ascii_case(DEFAULT_SLOT)) {
            saw_default_slot = true;
        }
        let updated = s.updated_at.as_deref().and_then(parse_time).unwrap_or(0);
        // An empty or missing-from-disk save is no save (nothing could come of it); one whose size RomM doesn't say still counts.
        if s.missing_from_fs == Some(true) || s.file_size_bytes == Some(0) {
            skipped.push((updated, s.id));
            continue;
        }
        let cand = ServerSave {
            id: s.id,
            md5: parse_md5(s.content_hash.clone()),
            size: s.file_size_bytes.unwrap_or(0),
            updated,
            device: s.origin_device_id.clone().filter(|d| !d.is_empty()),
            played: played_label(&s.labels),
        };
        if valid.as_ref().is_none_or(|cur| (cand.updated, cand.id) > (cur.updated, cur.id)) {
            valid = Some(cand);
        }
    }
    let skipped_on_top = skipped.iter().any(|&(u, id)| valid.as_ref().is_none_or(|v| (u, id) > (v.updated, v.id) || id > v.id));
    let upload_slot = if saw_default_slot { DEFAULT_SLOT } else { SLOT };
    // Saves in other slots (another emulator's uploads): said when there is none in the sync's slots, or when one of
    // them is newer than the save the sync works with and differs from it.
    let unsynced = match &valid {
        None if !outside.is_empty() => UnsyncedSaves::OutsideDefault,
        Some(v)
            if outside.iter().any(|s| {
                s.updated_at.as_deref().and_then(parse_time).unwrap_or(0) > v.updated && parse_md5(s.content_hash.clone()) != v.md5
            }) =>
        {
            UnsyncedSaves::OtherEmulatorOnRomm
        }
        _ => UnsyncedSaves::None,
    };
    SlotState {
        save: valid,
        device_name_hint: None,
        skipped_on_top,
        duplicate_default_channel: false,
        unsynced,
        target: SyncTarget::Legacy { upload_slot },
        problem: None,
    }
}

/// Whether `base`, agreed on for another channel or file than `target`, is still of the same save line (see `Run::apart`):
/// the same channel UUID, or any earlier channel or file of a game with one game file.
fn same_save_line(base: &Base, target: &SyncTarget) -> bool {
    match target {
        SyncTarget::Channel { channel_id, one_game_file, .. } => {
            *one_game_file || base.channel_id.as_deref().zip(channel_id.as_deref()).is_some_and(|(a, b)| a.eq_ignore_ascii_case(b))
        }
        SyncTarget::Legacy { .. } => false,
    }
}

/// Discard the last agreement only when switching to another save line.
fn needs_new_base(base: &Base, target: &SyncTarget) -> bool {
    !base_matches_target(base, target) && !same_save_line(base, target)
}

fn base_matches_target(base: &Base, target: &SyncTarget) -> bool {
    match target {
        SyncTarget::Channel { channel_id, rom_file_id, .. } => {
            let ch_ok = match (&base.channel_id, channel_id) {
                (None, _) => true,
                (Some(a), Some(b)) => a.eq_ignore_ascii_case(b),
                (Some(_), None) => false,
            };
            let file_ok = match (base.rom_file_id, *rom_file_id) {
                (None, _) | (_, None) => true,
                (Some(a), Some(b)) => a == b,
            };
            ch_ok && file_ok
        }
        SyncTarget::Legacy { .. } => base.channel_id.is_none(),
    }
}

/// "2026-12-03T23:14:29.080817+00:00", "…Z", "…" (UTC) → seconds since 1970.
pub fn parse_time(s: &str) -> Option<u64> {
    parse_time_micros(s).map(|(secs, _)| secs)
}

/// "2026-12-03T23:14:29.080817+00:00", "…Z", "…" (UTC) → (seconds since 1970, microseconds 0..999_999).
fn parse_time_micros(s: &str) -> Option<(u64, u32)> {
    let s = s.trim();
    let (date, rest) = s.split_once(['T', ' '])?;
    let mut d = date.split('-').map(|p| p.parse::<i64>().ok());
    let (y, m, day) = (d.next()??, d.next()??, d.next()??);
    if d.next().is_some() {
        return None;
    }
    let time_end = rest.find(['+', '-', 'Z']).unwrap_or(rest.len());
    let (time, zone) = rest.split_at(time_end);
    let mut t = time.split(':');
    let (hh, mm) = (t.next()?.parse::<i64>().ok()?, t.next()?.parse::<i64>().ok()?);
    let (ss, micros) = match t.next() {
        None => (0, 0),
        Some(x) if !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit() || b == b'.') => {
            let _ = x.parse::<f64>().ok().filter(|v| v.is_finite())?;
            let (sec_str, frac_str) = x.split_once('.').unwrap_or((x, ""));
            if frac_str.contains('.') {
                return None;
            }
            let sec = if sec_str.is_empty() { 0 } else { sec_str.parse::<i64>().ok()? };
            let mut us = 0u32;
            let mut scale = 100_000u32;
            for b in frac_str.bytes().take(6) {
                us += (b - b'0') as u32 * scale;
                scale /= 10;
            }
            (sec, us)
        }
        Some(_) => return None,
    };
    if t.next().is_some() {
        return None;
    }
    let offset = match zone {
        "" | "Z" => 0,
        z if !z.starts_with(['+', '-']) => return None,
        z => {
            let sign = if z.starts_with('-') { -1 } else { 1 };
            // "+01:00", "+0100", "+01": at most one colon, and only after the hours.
            let body = &z[1..];
            if body.matches(':').count() > 1 || body.find(':').is_some_and(|i| i != 2 || body.len() != 5) {
                return None;
            }
            let digits: String = body.chars().filter(|c| *c != ':').collect();
            if !digits.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            // "+01:00", "+0100", "+01".
            let (oh, om) = match digits.len() {
                2 => (digits.parse::<i64>().ok()?, 0),
                4 => (digits[..2].parse::<i64>().ok()?, digits[2..].parse::<i64>().ok()?),
                _ => return None,
            };
            if oh > 14 || om > 59 {
                return None;
            }
            sign * (oh * 3600 + om * 60)
        }
    };
    let month_days = match m {
        2 if (y % 4 == 0 && y % 100 != 0) || y % 400 == 0 => 29,
        2 => 28,
        4 | 6 | 9 | 11 => 30,
        _ => 31,
    };
    if !(1970..=9999).contains(&y) || !(1..=12).contains(&m) || !(1..=month_days).contains(&day) || !(0..=23).contains(&hh) || !(0..=59).contains(&mm) || !(0..=60).contains(&ss) {
        return None;
    }
    // Days from 1970-01-01 to the date (Howard Hinnant's days_from_civil).
    let y2 = if m <= 2 { y - 1 } else { y };
    let era = if y2 >= 0 { y2 } else { y2 - 399 } / 400;
    let yoe = y2 - era * 400;
    let doy = (153 * (if m > 2 { m - 3 } else { m + 9 }) + 2) / 5 + day - 1;
    let doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
    let days = era * 146_097 + doe - 719_468;
    let secs = u64::try_from(days * 86_400 + hh * 3600 + mm * 60 + ss - offset).ok()?;
    Some((secs, micros))
}

fn api(server: &str, path: &str) -> String {
    format!("{server}{path}")
}

/// RomM's newest active save of game `rom_id` across `default`, `autosave`, and RomM 5.5's `default` channel.
pub fn newest(net: &dyn Net, server: &str, token: &str, rom_id: u64) -> Result<Option<ServerSave>, Failure> {
    read_slot_state(net, server, token, rom_id, None, None, false, &AtomicBool::new(false)).map(|s| s.save)
}

/// Reads RomM's active save state across legacy playthrough slots (`autosave`, `default`) and RomM 5.5+ `default`
/// save channels, distinguishing confirmed channel responses, confirmed legacy servers, and transient/ambiguous errors.
#[allow(clippy::too_many_arguments)]
fn read_slot_state(
    net: &dyn Net,
    server: &str,
    token: &str,
    rom_id: u64,
    rom_file: Option<&RomFileHint>,
    expected_channel_id: Option<&str>,
    base_has_channel: bool,
    stop: &AtomicBool,
) -> Result<SlotState, Failure> {
    if stop.load(Ordering::Acquire) { return Err(Failure::Stopped); }
    let a = net.call("GET", &api(server, &format!("/api/saves?rom_id={rom_id}")), Some(token), None);
    if let Some(f) = a.failure() {
        return Err(f);
    }
    // Row by row: one odd old row (a field null) never hides the good ones, while raw channel hints stay visible.
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&a.body).map_err(|_| Failure::NotRomm)?;
    let raw_channel_ids: Vec<String> = rows
        .iter()
        .filter_map(|r| r.as_object()?.get("channel_id"))
        .filter(|v| !v.is_null())
        .map(|v| v.as_str().unwrap_or("").trim().to_string())
        .collect();
    let raw_has_channel_key = rows.iter().any(|r| r.as_object().is_some_and(|o| o.contains_key("channel_id")));
    let raw_has_channel_id_value = !raw_channel_ids.is_empty();
    let contradicts_legacy = raw_has_channel_key || raw_has_channel_id_value || base_has_channel || expected_channel_id.is_some();
    let list: Vec<SaveJson> = rows.into_iter().filter_map(|r| serde_json::from_value(r).ok()).collect();

    // Always query `GET /api/roms/{rom_id}` (even when `/api/saves` is empty) so RomM 5.5+ channels are never missed.
    if stop.load(Ordering::Acquire) { return Err(Failure::Stopped); }
    let detail = match query_rom_detail(net, server, token, rom_id, contradicts_legacy)? {
        RomDetailState::Legacy => {
            let refs: Vec<&SaveJson> = list.iter().collect();
            return Ok(select_legacy_rows(&refs));
        }
        RomDetailState::Channels(d) => d,
    };

    let target_file_id = resolve_target_file_id(&detail, rom_file)?;
    let one_game_file = detail.is_physical || active_game_files(&detail).len() == 1;

    // Post-upload verification checks the exact channel UUID that accepted the push, and also checks whether another
    // own `default` channel exists for the same target file / physical game.
    if let Some(want_cid) = expected_channel_id {
        let matched: Vec<&ChannelJson> = detail.channels.iter().filter(|c| c.id.eq_ignore_ascii_case(want_cid)).collect();
        if matched.len() != 1 {
            return Err(Failure::NotRomm);
        }
        let ch = matched[0];
        let ch_file_id = ch.rom_file_id.or(target_file_id);
        let same_target_defaults = detail
            .channels
            .iter()
            .filter(|c| c.is_own && c.label.eq_ignore_ascii_case(DEFAULT_SLOT))
            .filter(|c| detail.is_physical || ch_file_id.is_none_or(|fid| c.rom_file_id.is_none() || c.rom_file_id == Some(fid)))
            .count();
        let duplicate_default_channel = same_target_defaults > 1;
        if let Some(snap) = &ch.current {
            return Ok(validate_channel_current(
                ch,
                snap,
                &list,
                target_file_id,
                detail.is_physical,
                one_game_file,
                detail.user_id,
                duplicate_default_channel,
            ));
        }
        return Ok(SlotState {
            save: None,
            device_name_hint: None,
            skipped_on_top: false,
            duplicate_default_channel,
            unsynced: UnsyncedSaves::None,
            target: SyncTarget::Channel {
                channel_id: Some(ch.id.clone()),
                rom_file_id: ch_file_id,
                is_physical: detail.is_physical,
                expected_current_id: None,
                is_hardcore: ch.is_hardcore,
                user_id: detail.user_id,
                existing_channel_ids: Vec::new(),
                one_game_file,
            },
            problem: None,
        });
    }

    let own_defaults: Vec<&ChannelJson> = detail
        .channels
        .iter()
        .filter(|c| c.is_own && c.label.eq_ignore_ascii_case(DEFAULT_SLOT))
        .collect();

    let (chosen, duplicate_default_channel) = select_own_default_channel(&detail, target_file_id)?;

    if let Some(ch) = chosen {
        // Confirmed active channel: exclusively use its validated `current` snapshot; never fall back to legacy/branch rows.
        if let Some(snap) = &ch.current {
            let mut st = validate_channel_current(
                ch,
                snap,
                &list,
                target_file_id,
                detail.is_physical,
                one_game_file,
                detail.user_id,
                duplicate_default_channel,
            );
            note_unreached(&mut st, &detail, &list, Some(&ch.id), target_file_id);
            return Ok(st);
        }
        // Confirmed empty channel on a RomM 5.5+ server: reject contradictory unslotted channel rows. Any pre-upgrade
        // legacy slot row may still be read for download/comparison, but uploads ALWAYS stay on native `POST /api/snapshots`.
        if list.iter().any(|s| s.channel_id.as_deref().is_some_and(|cid| cid.eq_ignore_ascii_case(&ch.id)) && s.slot.is_none()) {
            return Err(Failure::NotRomm);
        }
        let has_unlinked_active = list.iter().any(|s| is_active_slot(s.slot.as_deref()) && s.channel_id.is_none());
        if own_defaults.len() > 1 && has_unlinked_active {
            return Err(Failure::NotRomm);
        }
        let file_id = ch.rom_file_id.or(target_file_id);
        if !detail.is_physical && file_id.is_none() {
            return Err(Failure::NotRomm);
        }
        let legacy_rows: Vec<&SaveJson> = list
            .iter()
            .filter(|s| {
                is_active_slot(s.slot.as_deref())
                    && (s.channel_id.as_deref().is_some_and(|cid| cid.eq_ignore_ascii_case(&ch.id))
                        || (s.channel_id.is_none() && own_defaults.len() == 1))
            })
            .collect();
        let legacy = (!legacy_rows.is_empty()).then(|| select_legacy_rows(&legacy_rows));
        let save = legacy.as_ref().and_then(|l| l.save.clone());
        let mut st = SlotState {
            save,
            device_name_hint: None,
            skipped_on_top: legacy.as_ref().is_some_and(|l| l.skipped_on_top),
            duplicate_default_channel,
            unsynced: UnsyncedSaves::None,
            target: SyncTarget::Channel {
                channel_id: Some(ch.id.clone()),
                rom_file_id: file_id,
                is_physical: detail.is_physical,
                expected_current_id: None,
                is_hardcore: ch.is_hardcore,
                user_id: detail.user_id,
                existing_channel_ids: Vec::new(),
                one_game_file,
            },
            problem: None,
        };
        note_unreached(&mut st, &detail, &list, Some(&ch.id), target_file_id);
        return Ok(st);
    }

    // No owned `default` channel yet for this target file. Check that save list channel IDs do not contradict `user_channels`.
    for cid in &raw_channel_ids {
        if cid.is_empty() || !detail.channels.iter().any(|c| c.id.eq_ignore_ascii_case(cid)) {
            return Err(Failure::NotRomm);
        }
    }
    let unlinked_legacy: Vec<&SaveJson> = list
        .iter()
        .filter(|s| is_active_slot(s.slot.as_deref()) && s.channel_id.is_none())
        .collect();
    if !unlinked_legacy.is_empty() && !own_defaults.is_empty() {
        return Err(Failure::NotRomm);
    }
    if !detail.is_physical && target_file_id.is_none() {
        return Err(Failure::NotRomm);
    }
    let legacy = (!unlinked_legacy.is_empty()).then(|| select_legacy_rows(&unlinked_legacy));
    let save = legacy.as_ref().and_then(|l| l.save.clone());
    let mut st = SlotState {
        save,
        device_name_hint: None,
        skipped_on_top: legacy.as_ref().is_some_and(|l| l.skipped_on_top),
        duplicate_default_channel: false,
        unsynced: UnsyncedSaves::None,
        target: SyncTarget::Channel {
            channel_id: None,
            rom_file_id: target_file_id,
            is_physical: detail.is_physical,
            expected_current_id: None,
            is_hardcore: false,
            user_id: detail.user_id,
            existing_channel_ids: detail.channels.iter().map(|c| c.id.clone()).collect(),
            one_game_file,
        },
        problem: None,
    };
    note_unreached(&mut st, &detail, &list, None, target_file_id);
    Ok(st)
}

/// One state entry inside a RomM 5.5+ snapshot's state bank (`states[core][slot]`): another program's state, which the
/// Continue sync only counts (`romm_states::server_states`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct SnapshotBankState {
    /// The bank's key (`states[core]`).
    pub(crate) core: String,
    pub(crate) id: u64,
    /// The entry's own `core` and `emulator` metadata, when it carries any: they must agree with the bank key.
    pub(crate) core_meta: Option<String>,
    pub(crate) emulator_meta: Option<String>,
}

/// States held by the resolved `default` channel's `current` snapshot on RomM 5.5+, plus the count of states sitting
/// in other own channels of the same game file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct ChannelSnapshotStates {
    pub(crate) states: Vec<SnapshotBankState>,
    pub(crate) other_channel_states: usize,
}

fn parse_snapshot_states(raw: Option<&serde_json::Value>) -> Vec<SnapshotBankState> {
    let Some(cores) = raw.and_then(|v| v.as_object()) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (core, slots_val) in cores {
        let Some(slots) = slots_val.as_object() else { continue };
        for st_val in slots.values() {
            let Some(obj) = st_val.as_object() else { continue };
            if obj.get("missing_from_fs").and_then(|v| v.as_bool()) == Some(true) {
                continue;
            }
            let Some(id) = obj.get("id").and_then(|v| v.as_u64()).filter(|&id| id > 0) else { continue };
            // A bank entry without a file or a checksum is no state RomM can hand out.
            if obj.get("file_size_bytes").and_then(|v| v.as_u64()).filter(|&s| s > 0).is_none()
                || parse_md5(obj.get("content_hash").and_then(|v| v.as_str()).map(str::to_string)).is_none()
            {
                continue;
            }
            let text = |k: &str| obj.get(k).and_then(|v| v.as_str()).map(str::trim).filter(|v| !v.is_empty()).map(str::to_string);
            out.push(SnapshotBankState { core: core.clone(), id, core_meta: text("core"), emulator_meta: text("emulator") });
        }
    }
    out
}

/// Reads the resolved `default` channel's current snapshot state bank on RomM 5.5+ (`GET /api/roms/{rom_id}`),
/// using the exact same file and channel selection rules as save sync. `Ok(None)`: no bank to use (a legacy server, a
/// game RomM doesn't list, or a game of several files whose launched file or channel isn't clear). `Err`: RomM couldn't
/// be asked (unreachable, timed out, a server error, signed out) or didn't answer as RomM: the caller says so instead of
/// reporting the Continue as up to date without the bank.
pub(crate) fn channel_snapshot_states(
    net: &dyn Net,
    server: &str,
    token: &str,
    rom_id: u64,
    rom_file: Option<&RomFileHint>,
) -> Result<Option<ChannelSnapshotStates>, Failure> {
    let detail = match query_rom_detail(net, server, token, rom_id, false) {
        Ok(RomDetailState::Channels(detail)) => detail,
        Ok(RomDetailState::Legacy) | Err(Failure::Gone) => return Ok(None),
        Err(f) => return Err(f),
    };
    let Ok(target_file_id) = resolve_target_file_id(&detail, rom_file) else { return Ok(None) };
    let Ok((chosen, _)) = select_own_default_channel(&detail, target_file_id) else { return Ok(None) };
    let chosen_id = chosen.map(|c| c.id.as_str());
    let other_channel_states: usize = detail
        .channels
        .iter()
        .filter(|c| c.is_own && chosen_id.is_none_or(|id| !c.id.eq_ignore_ascii_case(id)))
        .filter(|c| same_target_channel(&detail, c, target_file_id))
        .filter_map(|c| c.current.as_ref())
        .map(|snap| parse_snapshot_states(snap.states.as_ref()).len())
        .sum();
    let Some(snap) = chosen.and_then(|c| c.current.as_ref()) else {
        return Ok((other_channel_states > 0).then_some(ChannelSnapshotStates { states: Vec::new(), other_channel_states }));
    };
    let states = parse_snapshot_states(snap.states.as_ref());
    Ok(Some(ChannelSnapshotStates { states, other_channel_states }))
}

#[derive(Deserialize)]
struct DeviceJson {
    #[serde(default)]
    name: Option<String>,
}

/// The name RomM knows a device by, for the shelf ("RG35XX Plus"); pocket-ui's own way of naming itself
/// ("pocket-ui (RG35XX Plus)") is shortened to the handheld. None when it is this Pocket or RomM doesn't say.
pub fn device_name(net: &dyn Net, server: &str, token: &str, device: &str, me: Option<&str>) -> Option<String> {
    if Some(device) == me || !device.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-') {
        return None;
    }
    let a = net.call("GET", &api(server, &format!("/api/devices/{device}")), Some(token), None);
    if a.status != 200 {
        return None;
    }
    let name = serde_json::from_slice::<DeviceJson>(&a.body).ok()?.name?;
    short_device_name(&name)
}

// ---- deciding -----------------------------------------------------------------------------------------------------

/// What one game's sync does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Step {
    /// The same on both sides (or nothing anywhere).
    Nothing,
    /// Only RomM's changed: it comes down.
    Fetch,
    /// Only ours changed (or RomM has none): it goes up.
    Send,
    /// Both changed since they last agreed: the newer wins, the other is kept.
    Apart,
}

/// The step for the save here (`local`: its MD5), the last agreed version and RomM's newest.
pub fn decide(local: Option<&str>, base: Option<&Base>, server: Option<&ServerSave>) -> Step {
    let Some(server) = server else {
        return if local.is_some() { Step::Send } else { Step::Nothing };
    };
    let Some(local) = local else { return Step::Fetch };
    if server.md5.as_deref() == Some(local) {
        return Step::Nothing;
    }
    let Some(base) = base else { return Step::Apart };
    // Bytes whose upload has no answer yet are ours to send, also when they are the ones once agreed on: RomM listed the
    // game anew, and an older save there was decided against.
    let ours_changed = local != base.md5 || base.owes(local);
    // A server that names no MD5: its version is its id.
    let theirs_changed = match &server.md5 {
        Some(m) => *m != base.md5,
        None => server.id != base.id,
    };
    match (ours_changed, theirs_changed) {
        (false, false) => Step::Nothing,
        (false, true) => Step::Fetch,
        (true, false) => Step::Send,
        (true, true) => Step::Apart,
    }
}

/// Played apart: whether ours is the newer one. A clock that was never set never wins; the same second goes to RomM's.
pub fn ours_newer(local_time: u64, server_time: u64) -> bool {
    local_time >= CLOCK_SET && local_time > server_time
}

// ---- this Pocket's side -------------------------------------------------------------------------------------------

/// Why a save wasn't put in place.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum PlaceError {
    /// The save changed, or the game or an import has it: nothing was changed, the next sync decides anew.
    Changed,
    /// Nothing was changed.
    Failed(String),
    /// The save may be in place and may not be, or its Continue couldn't be put back: the card didn't confirm it. The note
    /// stays ([`op`]).
    Unsure(String),
}

impl PlaceError {
    fn words(self) -> String {
        match self {
            PlaceError::Changed => CHANGED.into(),
            PlaceError::Failed(why) | PlaceError::Unsure(why) => why,
        }
    }
}

impl From<String> for PlaceError {
    fn from(why: String) -> PlaceError {
        if why == CHANGED { PlaceError::Changed } else { PlaceError::Failed(why) }
    }
}

impl From<std::io::Error> for PlaceError {
    fn from(e: std::io::Error) -> PlaceError {
        PlaceError::Failed(e.to_string())
    }
}

/// Writes down what is about to change, with the moments that make way.
pub type Note<'a> = &'a mut dyn FnMut(Vec<Park>) -> Result<(), String>;

/// Where a game's save is on this Pocket, and how a save is put there.
pub trait Place {
    /// The save now and its file time (seconds since 1970); None when the game has none yet. A file larger than
    /// [`MAX_SAVE`] is an error, never read into memory.
    fn read(&self) -> std::io::Result<Option<(Vec<u8>, u64)>>;
    /// Puts `bytes` in the save's place, keeping the save there now first (in the game's save history, or a backup).
    /// `still` is asked right before anything is written (after Syncthing holds still): Err from it stops the install.
    /// The save gets the time `at` it was played, unless that is from a clock never set. All of it happens under the game's
    /// lock: while the game plays, or an import isn't finished with it, `CHANGED` says that the next sync decides again.
    /// Err: nothing was changed.
    fn install(&self, bytes: &[u8], at: u64, still: &dyn Fn() -> Result<(), String>) -> Result<(), String>;
    /// [`Place::install`] with `note` called once under the game's lock, after everything that can refuse and before the
    /// first change. Err from it stops the install.
    fn install_noted(&self, bytes: &[u8], at: u64, still: &dyn Fn() -> Result<(), String>, note: Note) -> Result<(), PlaceError> {
        note(Vec::new())?;
        Ok(self.install(bytes, at, still)?)
    }
    /// Where the save lies, so that its replacement can be finished at the game's start. None: only at its next sync.
    fn files(&self) -> Option<Files> {
        None
    }
    /// Keeps `bytes` beside the save as an older version (the save history, or a backup), the save itself untouched:
    /// RomM's save that ours replaces there is kept here too, whatever RomM keeps.
    fn keep(&self, bytes: &[u8]) -> Result<(), String>;
    /// The save's file name, as it goes to RomM ("Golden Sun.srm").
    fn name(&self) -> String;
    /// This place keeps the save's earlier versions by itself (the save history, which takes one at every game's start);
    /// without it, RomM's version is kept here before ours goes over it (a RomM set to keep one version drops it).
    fn keeps_history(&self) -> bool;
    /// When the game's Continue state was written, if it has one (play kept there, not in the battery save).
    fn continue_time(&self) -> Option<u64> {
        None
    }
}

/// Whether saves may be written now: closed while a game runs or is about to start (the start that stopped waiting for
/// its sync closes it at once), open again when it ended. A save that would come down while it is closed comes at the
/// next sync. One for the whole program (the App's); tests make their own.
///
/// A sync takes a ticket when it starts ([`Gate::ticket`]); it may write only while the gate is open *and* no game
/// started since: a sync that began before a game never writes after it, even once that game ended (its view of the
/// save is old by then).
pub struct Gate(Mutex<(bool, u64)>, Mutex<Weak<Wake>>);

/// One pass from the route check through the last save. The gate holds a
/// weak reference so dropping a queued event also releases the slot.
#[derive(Debug)]
pub struct Wake {
    cancelled: AtomicBool,
    waiter: std::sync::OnceLock<std::thread::Thread>,
}

impl Wake {
    pub fn cancelled(&self) -> bool {
        self.cancelled.load(Ordering::Acquire)
    }

    /// A launch or suspend wakes the route probe immediately, including
    /// when the next offline check is several seconds away.
    pub fn pause(&self, delay: std::time::Duration) {
        self.waiter.get_or_init(std::thread::current);
        if !self.cancelled() {
            std::thread::park_timeout(delay);
        }
    }
}

impl Default for Gate {
    fn default() -> Self {
        Gate(Mutex::new((true, 0)), Mutex::default())
    }
}

impl Gate {
    pub fn romm_woke(&self) -> Option<Arc<Wake>> {
        let mut slot = self.1.lock().unwrap_or_else(|e| e.into_inner());
        if slot.upgrade().is_some_and(|pass| !pass.cancelled()) || self.ticket().is_none() {
            return None;
        }
        let pass = Arc::new(Wake { cancelled: AtomicBool::new(false), waiter: Default::default() });
        *slot = Arc::downgrade(&pass);
        Some(pass)
    }

    pub fn cancel_wake(&self) {
        if let Some(pass) = self.1.lock().unwrap_or_else(|e| e.into_inner()).upgrade() {
            pass.cancelled.store(true, Ordering::Release);
            if let Some(thread) = pass.waiter.get() {
                thread.unpark();
            }
        }
    }

    fn state(&self) -> std::sync::MutexGuard<'_, (bool, u64)> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// No write after this, and none of any sync that began before; waits for one under way.
    pub fn close(&self) {
        self.cancel_wake();
        let mut s = self.state();
        s.0 = false;
        s.1 += 1;
    }

    /// The game ended (or never started): syncs that begin now may write.
    pub fn open(&self) {
        self.state().0 = true;
    }

    /// A sync begins: its ticket, None while a game runs.
    pub fn ticket(&self) -> Option<u64> {
        let s = self.state();
        s.0.then_some(s.1)
    }

    fn write<T>(&self, ticket: u64, f: impl FnOnce() -> T) -> Option<T> {
        let s = self.state();
        (s.0 && s.1 == ticket).then(f)
    }
}

/// `f` runs only while no game started since `ticket` was taken ([`Gate::ticket`]), with the gate held: a start waits
/// for it. None when a game started meanwhile. For the Continue sync (`romm_states`), which writes only renames here.
pub(crate) fn gate_write<T>(gate: &Gate, ticket: u64, f: impl FnOnce() -> T) -> Option<T> {
    gate.write(ticket, f)
}

/// What one game's sync did, for the shelf.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Nothing to do: the same on both sides (or the sync is no longer wanted: switched off, unpaired).
    Same,
    /// RomM's save came down (`from`: the handheld that made it, when RomM says).
    Fetched { from: Option<String> },
    /// Ours went up.
    Sent,
    /// Played apart; ours was newer: it went up; RomM's is kept here as an older version (and on RomM).
    KeptOurs,
    /// Played apart; RomM's was newer: it came down, ours is kept here as an older version.
    KeptTheirs { from: Option<String> },
    /// RomM has another save, but this Pocket's Continue state is newer play: nothing replaced, RomM's is kept here.
    KeptAside,
    /// RomM couldn't be asked (no network, an error): the save here plays, and waits if it changed.
    Waiting(Failure),
    /// RomM has a newer save, but it couldn't come down (the connection broke): the save here plays, said so.
    NotFetched(Failure),
    /// A save couldn't be read or put in place (the card, the save history), or RomM gives no checksum: nothing changed.
    Failed(String),
    /// A game runs or is about to start: the save comes next time.
    Late,
}

/// The way to RomM for one sync.
pub struct Ctx<'a> {
    pub net: &'a dyn Net,
    pub server: &'a str,
    pub token: &'a str,
    /// RomM's id of this Pocket (the pairing's): uploads name it, so RomM refuses one over a version not seen here.
    pub device_id: Option<&'a str>,
    pub data_dir: &'a Path,
    /// What RomM records as the save's emulator ("pocket-ui", or the core's name).
    pub emulator: &'a str,
    /// Whether this sync is still wanted (the switch on, the same pairing), asked under the one-sync lock before
    /// anything is read or written: a job queued before the switch went off or the Pocket was unpaired does nothing.
    pub wanted: &'a dyn Fn() -> bool,
    /// No save is written while it is closed ([`Gate`]).
    pub gate: &'a Gate,
}

/// Why an install stopped: the save changed, or the sync is no longer wanted, since the sync decided.
const CHANGED: &str = "the save changed meanwhile";
/// The player has to choose first ([`Conflict`]).
pub const TWO_SAVES: &str = "RomM and this Pocket have different saves of this game, and one has to be chosen";
/// RomM took the bytes but keeps another version on top.
const NOT_ON_TOP: &str = "RomM keeps another version of this save on top";

/// No save yet: an empty file, or one all of one byte (a cartridge's blank memory a core wrote at a first start).
pub(crate) fn is_blank(b: &[u8]) -> bool {
    b.is_empty() || (b.iter().all(|x| *x == b[0]) && (b[0] == 0 || b[0] == 0xff))
}

/// Serializes regular syncs and local commits. A wake request alone can
/// overlap a launch. It loses its right to commit before the launch reads.
/// One sync at a time in the whole program: the after-game sync of one game and the start of the next never cross.
pub(crate) static ONE: Mutex<()> = Mutex::new(());

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// A small file that is on the card for good, or an error.
fn write_sure(path: &Path, bytes: &[u8]) -> Result<(), String> {
    if let Some(d) = path.parent() {
        crate::fsutil::create_dir_all_checked(d).map_err(|e| e.to_string())?;
    }
    crate::fsutil::write_atomic_checked(path, bytes).map_err(|e| e.to_string())
}

fn work_dir(data_dir: &Path) -> PathBuf {
    crate::romm::dir(data_dir).join(WORK_DIR)
}

/// Whether a 404 JSON body from RomM explicitly says this Pocket's `device_id` was deleted
/// (`{"detail":"Device with ID <id> not found"}`). Anything ambiguous falls through to [`device_deleted`].
fn is_device_not_found(body: &[u8], device_id: &str) -> bool {
    if device_id.is_empty() {
        return false;
    }
    let Some(detail) = serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("detail").and_then(|d| d.as_str()).map(str::to_string))
    else {
        return false;
    };
    let norm = detail.trim().trim_end_matches('.').to_ascii_lowercase();
    let id = device_id.to_ascii_lowercase();
    norm == format!("device with id {id} not found") || norm == format!("device {id} not found")
}

/// Whether RomM reports this Pocket's registered device record as gone (`GET /api/devices/{id}` -> 404).
fn device_deleted(ctx: &Ctx) -> bool {
    let Some(d) = ctx.device_id else { return false };
    let a = ctx.net.call("GET", &api(ctx.server, &format!("/api/devices/{}", crate::romm::encode_segment(d))), Some(ctx.token), None);
    a.status == 404
}

/// The save of version `s` from RomM, whole and as RomM describes it, or why not. Only a version with RomM's MD5 is
/// taken ([`sync_game`] asks for none without).
fn download(ctx: &Ctx, s: &ServerSave, stop: &AtomicBool) -> Result<Vec<u8>, Outcome> {
    let Some(md5) = &s.md5 else { return Err(Outcome::Failed("RomM gives no checksum for this save".into())) };
    if s.size > MAX_SAVE {
        return Err(Outcome::Failed(format!("RomM's save is {} bytes, not a battery save", s.size)));
    }
    let dir = work_dir(ctx.data_dir);
    std::fs::create_dir_all(&dir).map_err(|e| Outcome::Failed(e.to_string()))?;
    let part = dir.join(format!("down-{}-{:?}", s.id, std::thread::current().id()));
    let _ = std::fs::remove_file(&part);
    let mut url = api(ctx.server, &format!("/api/saves/{}/content", s.id));
    if let Some(d) = ctx.device_id {
        url.push_str(&format!("?device_id={}", crate::romm::encode_segment(d)));
    }
    if stop.load(Ordering::Acquire) { return Err(Outcome::Late); }
    let got = ctx.net.fetch(&url, ctx.token, &part, if s.size > 0 { s.size } else { MAX_SAVE }, stop, &|_| {});
    // Never more than the save RomM described (or a battery save's most) is read back.
    let bytes = match std::fs::metadata(&part) {
        Ok(m) if (s.size > 0 && m.len() == s.size) || (s.size == 0 && m.len() > 0 && m.len() <= MAX_SAVE) => std::fs::read(&part),
        Ok(_) => Ok(Vec::new()),
        Err(e) => Err(e),
    };
    let _ = std::fs::remove_file(&part);
    match got {
        Fetched::Done => {}
        Fetched::Status(404) if !stop.load(Ordering::Acquire) && device_deleted(ctx) => return Err(Outcome::Waiting(Failure::SignedOut)),
        Fetched::Status(code) => return Err(Outcome::Waiting(Failure::of_status(code).unwrap_or(Failure::Server(code)))),
        Fetched::Unreachable => return Err(Outcome::Waiting(Failure::Unreachable)),
        Fetched::Unanswered(why) => return Err(Outcome::Waiting(why)),
        Fetched::NoSpace | Fetched::CantWrite => return Err(Outcome::Failed("the save couldn't be written to the card".into())),
        _ => return Err(Outcome::Waiting(Failure::Broke)),
    }
    let bytes = bytes.map_err(|e| Outcome::Failed(e.to_string()))?;
    // Never a cut file in a save's place: the size and the MD5 RomM gave.
    if bytes.is_empty() || (s.size > 0 && bytes.len() as u64 != s.size) || crate::md5::hex(&bytes) != *md5 {
        return Err(Outcome::Waiting(Failure::WrongSize));
    }
    Ok(bytes)
}

/// RomM's channel holds a Hardcore snapshot: softcore writes never downgrade it automatically.
const HARDCORE_CHANNEL: &str = "RomM's save channel is in Hardcore mode";

/// What an upload found.
enum Sent {
    /// RomM keeps it: its save row id there.
    Kept(u64),
    /// RomM has a version this Pocket hasn't seen (409).
    Behind,
    /// RomM refused to downgrade a Hardcore channel (409 `hardcore_downgrade` or `channel.is_hardcore`).
    HardcoreProtected,
    /// A game started since the sync began: nothing went up.
    Late,
    /// RomM took the bytes but keeps another version on top (5.0 does so for bytes it had already): asking again
    /// changes nothing, said as a save that didn't sync.
    NotOnTop,
    Failed(Failure),
}

#[derive(Deserialize)]
struct IdJson {
    id: u64,
}

#[derive(Deserialize)]
struct SnapshotPushReply {
    id: u64,
    #[serde(default)]
    channel_id: Option<String>,
    #[serde(default)]
    save: Option<SnapshotSaveJson>,
}

fn is_hardcore_downgrade(body: &[u8]) -> bool {
    serde_json::from_slice::<serde_json::Value>(body)
        .ok()
        .and_then(|v| v.get("hardcore_downgrade").and_then(|b| b.as_bool()))
        == Some(true)
}

/// Writes the exact hashed bytes to a staging file, verifies `ready` right before the POST, runs `send`, and cleans up.
fn stage_and_send(
    ctx: &Ctx,
    rom_id: u64,
    bytes: &[u8],
    ready: &dyn Fn() -> bool,
    send: impl FnOnce(&Path) -> crate::romm::Answer,
) -> Result<crate::romm::Answer, Sent> {
    let dir = work_dir(ctx.data_dir);
    if std::fs::create_dir_all(&dir).is_err() {
        return Err(Sent::Failed(Failure::CantWrite));
    }
    // The bytes that were hashed go, not the file again (it can't change meanwhile, but this says so).
    let file = dir.join(format!("up-{rom_id}-{:?}", std::thread::current().id()));
    if crate::fsutil::write_atomic(&file, bytes).is_err() {
        return Err(Sent::Failed(Failure::CantWrite));
    }
    if !ready() {
        let _ = std::fs::remove_file(&file);
        return Err(Sent::Late);
    }
    let a = send(&file);
    let _ = std::fs::remove_file(&file);
    Ok(a)
}

/// Legacy `POST /api/saves` upload for proven legacy servers (<= 5.4, confirmed HTTP 200 without `user_channels`).
/// Always sends `overwrite=false` so RomM's server-side conflict check can never be bypassed across a concurrent upload.
#[allow(clippy::too_many_arguments)]
fn upload_legacy(ctx: &Ctx, rom_id: u64, slot: &str, name: &str, bytes: &[u8], md5: &str, ready: &dyn Fn() -> bool) -> Sent {
    let mut url = api(ctx.server, &format!("/api/saves?rom_id={rom_id}&slot={slot}"));
    if !ctx.emulator.is_empty() {
        url.push_str(&format!("&emulator={}", crate::romm::encode_segment(ctx.emulator)));
    }
    url.push_str(&format!("&content_hash={md5}&overwrite=false"));
    if let Some(d) = ctx.device_id {
        url.push_str(&format!("&device_id={}", crate::romm::encode_segment(d)));
    }
    let a = match stage_and_send(ctx, rom_id, bytes, ready, |file| ctx.net.upload(&url, ctx.token, "saveFile", name, file)) {
        Ok(a) => a,
        Err(s) => return s,
    };
    match a.status {
        409 => Sent::Behind,
        404 if ctx.device_id.is_some_and(|d| is_device_not_found(&a.body, d) || (ready() && device_deleted(ctx))) => Sent::Failed(Failure::SignedOut),
        200..=299 => match serde_json::from_slice::<IdJson>(&a.body) {
            Ok(j) => Sent::Kept(j.id),
            Err(_) => Sent::Failed(Failure::NotRomm),
        },
        s => Sent::Failed(a.failure().unwrap_or(Failure::Server(s))),
    }
}

/// Native RomM 5.5+ `POST /api/snapshots` push: sends explicit `expected_current_id` and `parent_snapshot_id` so RomM
/// checks concurrency atomically under its channel lock (409 on any concurrent push), carries the parent's state bank
/// forward untouched, and never downgrades a Hardcore channel.
/// Returns `Ok((save_id, snapshot_id, channel_id))` on HTTP 2xx, or `Err(Sent)` on conflict/error.
#[allow(clippy::too_many_arguments)]
fn upload_snapshot(
    ctx: &Ctx,
    rom_id: u64,
    channel_id: Option<&str>,
    creating_channel: bool,
    rom_file_id: Option<u64>,
    is_physical: bool,
    expected_current_id: Option<u64>,
    name: &str,
    bytes: &[u8],
    md5: &str,
    ready: &dyn Fn() -> bool,
) -> Result<(u64, u64, String), Sent> {
    if !is_physical && rom_file_id.is_none() {
        return Err(Sent::Failed(Failure::NotRomm));
    }
    let mut manifest = serde_json::Map::new();
    if is_physical {
        manifest.insert("rom_id".into(), serde_json::json!(rom_id));
    } else {
        manifest.insert("rom_file_id".into(), serde_json::json!(rom_file_id.unwrap()));
    }
    if let Some(cid) = channel_id {
        manifest.insert("channel_id".into(), serde_json::json!(cid));
    }
    // When creating a new `default` channel, always send `label` alongside any deterministic `channel_id` so RomM 5.5+
    // locks/creates that exact UUID atomically under `channels.id` primary-key uniqueness.
    if creating_channel || channel_id.is_none() {
        manifest.insert("label".into(), serde_json::json!(DEFAULT_SLOT));
    }
    // Always include both keys explicitly (even as JSON null for an empty channel) so RomM never infers another base
    // and always carries the parent snapshot's existing state bank forward.
    manifest.insert("expected_current_id".into(), serde_json::json!(expected_current_id));
    manifest.insert("parent_snapshot_id".into(), serde_json::json!(expected_current_id));
    manifest.insert(
        "save".into(),
        serde_json::json!({
            "hash": md5,
            "shape": "SINGLE",
            "format": "native",
        }),
    );
    manifest.insert("is_hardcore".into(), serde_json::json!(false));
    manifest.insert("approve_hardcore_downgrade".into(), serde_json::json!(false));
    if !ctx.emulator.is_empty() {
        manifest.insert("emulator".into(), serde_json::json!(ctx.emulator));
        if !ctx.emulator.eq_ignore_ascii_case("pocket-ui") {
            manifest.insert("core".into(), serde_json::json!(ctx.emulator));
        }
    }
    let manifest_json = serde_json::Value::Object(manifest).to_string();
    let mut url = api(ctx.server, "/api/snapshots");
    if let Some(d) = ctx.device_id {
        url.push_str(&format!("?device_id={}", crate::romm::encode_segment(d)));
    }
    let a = stage_and_send(ctx, rom_id, bytes, ready, |file| {
        ctx.net.upload_with_fields(&url, ctx.token, &[("manifest", &manifest_json)], "save", name, file)
    })?;
    match a.status {
        409 if is_hardcore_downgrade(&a.body) => Err(Sent::HardcoreProtected),
        409 => Err(Sent::Behind),
        404 if ctx.device_id.is_some_and(|d| is_device_not_found(&a.body, d) || (ready() && device_deleted(ctx))) => Err(Sent::Failed(Failure::SignedOut)),
        200..=299 => match serde_json::from_slice::<SnapshotPushReply>(&a.body) {
            Ok(r) if r.id > 0 => {
                let Some(returned_cid) = r.channel_id.filter(|c| !c.trim().is_empty()) else {
                    return Err(Sent::Failed(Failure::NotRomm));
                };
                if channel_id.is_some_and(|want| !want.eq_ignore_ascii_case(&returned_cid)) {
                    return Err(Sent::Failed(Failure::NotRomm));
                }
                let Some(save_id) = r.save.map(|s| s.id).filter(|&id| id > 0) else {
                    return Err(Sent::Failed(Failure::NotRomm));
                };
                Ok((save_id, r.id, returned_cid))
            }
            _ => Err(Sent::Failed(Failure::NotRomm)),
        },
        s => Err(Sent::Failed(a.failure().unwrap_or(Failure::Server(s)))),
    }
}

/// One game's sync, under the one-sync lock. Everything it changes in the book goes through here.
struct Run<'a> {
    ctx: &'a Ctx<'a>,
    rom_id: u64,
    rom_file: Option<&'a RomFileHint>,
    place: &'a dyn Place,
    book: Book,
    /// Wake requests yield the sync lock during network I/O.
    wake: bool,
    expected: Option<Base>,
    stop: &'a AtomicBool,
    installed: Option<&'a Mutex<Option<Outcome>>>,
    local: Option<(Vec<u8>, u64, String, u64)>,
    /// The gate's ticket from the sync's start ([`Gate::ticket`]).
    ticket: u64,
    /// Sync target resolved for this run (confirmed RomM 5.5+ channel or proven legacy slot).
    target: SyncTarget,
    /// Optional human device name from RomM 5.5's channel response for the current server save.
    device_name_hint: Option<String>,
    /// The account this sync runs for ([`late::owner`]).
    owner: String,
    late: late::Late,
}

/// The channel, file and current snapshot `target` stands for.
fn binding(target: &SyncTarget) -> (Option<String>, Option<u64>, Option<u64>) {
    match target {
        SyncTarget::Channel { channel_id, rom_file_id, expected_current_id, .. } => (channel_id.clone(), *rom_file_id, *expected_current_id),
        SyncTarget::Legacy { .. } => (None, None, None),
    }
}

impl Run<'_> {
    fn active(&self) -> bool {
        !self.stop.load(Ordering::Acquire) && (self.ctx.wanted)()
    }

    fn is_channel_target(&self) -> bool {
        matches!(self.target, SyncTarget::Channel { .. })
    }

    fn channel_is_hardcore(&self) -> bool {
        matches!(self.target, SyncTarget::Channel { is_hardcore: true, .. })
    }

    fn target_binding(&self) -> (Option<String>, Option<u64>, Option<u64>) {
        binding(&self.target)
    }

    fn local_md5(&self) -> Option<&str> {
        self.local.as_ref().map(|(_, _, m, _)| m.as_str())
    }

    /// What the book says of this game, when it is of the save line this sync runs on.
    fn entry(&self) -> Option<&Base> {
        self.book.games.get(&self.rom_id).filter(|b| !needs_new_base(b, &self.target))
    }

    /// Another agreement takes the place of what was sent without an answer: noted for good ([`late`]). What couldn't be
    /// noted is given back and has to stay in the book.
    fn hand_over(&mut self) -> Vec<Post> {
        let Some(b) = self.book.games.get(&self.rom_id) else { return Vec::new() };
        let open = b.open_posts();
        match late::add(self.ctx.data_dir, &self.owner, self.rom_id, &open) {
            Ok(()) => {
                self.late.take_in(&open);
                Vec::new()
            }
            Err(why) => {
                eprintln!("romm: an upload of game {} without an answer couldn't be noted: {why}", self.rom_id);
                open
            }
        }
    }

    /// RomM's version `s` is an upload of this Pocket that got no answer: that one arrived. Exactly one, and only when RomM
    /// names the device it was sent as: another with the same bytes can still be under way. True: the book changed and is to
    /// be saved, in one write with an agreement on `s` when there is one.
    fn landed(&mut self, s: &ServerSave) -> bool {
        let Some(b) = self.book.games.get_mut(&self.rom_id) else { return false };
        if s.device.is_none() || b.answered.is_some_and(|id| s.id <= id) || (s.md5.as_deref() == Some(b.md5.as_str()) && s.id <= b.id) {
            return false;
        }
        let mut posts = b.open_posts();
        let Some(i) = posts.iter().position(|p| s.md5.as_deref() == Some(p.md5.as_str()) && p.device == s.device) else { return false };
        posts.remove(i);
        b.set_posts(posts);
        b.answered = Some(s.id);
        true
    }

    /// The book on the card, unless the sync is no longer wanted (unpaired: its book is gone and stays gone).
    fn save_book(&mut self) -> bool {
        self.commit_book(false)
    }

    // Cancellation stops new work. It cannot undo a completed POST or rename.
    fn commit_book(&mut self, completed: bool) -> bool {
        let _one = self.wake.then(|| ONE.lock().unwrap_or_else(|e| e.into_inner()));
        if (!completed && self.stop.load(Ordering::Acquire)) || !(self.ctx.wanted)() {
            return false;
        }
        if self.wake {
            // File identities and preferences may have changed during the request.
            let Ok(mut latest) = Book::open(self.ctx.data_dir) else { return false };
            if latest.games.get(&self.rom_id) != self.expected.as_ref() {
                return false;
            }
            if let Some(base) = self.book.games.get(&self.rom_id) {
                latest.games.insert(self.rom_id, base.clone());
            }
            latest.synced_at = latest.synced_at.max(self.book.synced_at);
            if latest.save(self.ctx.data_dir).is_err() {
                return false;
            }
            self.expected = latest.games.remove(&self.rom_id);
            true
        } else {
            self.book.save(self.ctx.data_dir).is_ok()
        }
    }

    /// Both sides agree on this version now.
    fn agreed(&mut self, md5: String, id: u64) {
        let posts = self.hand_over();
        self.agree(md5, id, posts);
    }

    /// `posts`: what is still under way beside it.
    fn agree(&mut self, md5: String, id: u64, posts: Vec<Post>) {
        // A label owed for these very bytes goes on this version now (never on another's).
        let owed = self.book.games.get(&self.rom_id).and_then(|b| b.label_due.clone());
        let label_due = match owed {
            Some((m, t)) if m == md5 => (!self.send_label(id, t)).then_some((m, t)),
            // Owed for other bytes: that upload never landed, or another save came after it. Nothing to label.
            _ => None,
        };
        let (channel_id, rom_file_id, snapshot_id) = self.target_binding();
        let answered = self.book.games.get(&self.rom_id).and_then(|b| b.answered);
        let mut agreed = Base { md5, id, label_due, channel_id, rom_file_id, snapshot_id, answered, ..Base::default() };
        agreed.set_posts(posts);
        self.book.games.insert(self.rom_id, agreed);
        self.book.synced_at = now_secs();
        self.commit_book(true);
    }

    /// Nothing changed on either side: the agreement stands as it was (its time too: play kept in a Continue state since
    /// still counts as not on RomM), binds an adopted ROM-wide base to the confirmed channel/file, and sends any owed label.
    fn unchanged_both(&mut self, id: u64) {
        let (channel_id, rom_file_id, snapshot_id) = self.target_binding();
        let mut dirty = false;
        let posts = self.hand_over();
        if let Some(b) = self.book.games.get_mut(&self.rom_id) {
            if b.waiting || b.aside.is_some() || b.chosen || b.to_send.is_some() || b.open_posts() != posts {
                b.set_posts(posts);
                b.to_send = None;
                b.waiting = false;
                b.aside = None;
                b.chosen = false;
                dirty = true;
            }
            if b.id != id || b.channel_id != channel_id || b.rom_file_id != rom_file_id || b.snapshot_id != snapshot_id {
                b.id = id;
                b.channel_id = channel_id;
                b.rom_file_id = rom_file_id;
                b.snapshot_id = snapshot_id;
                dirty = true;
            }
        }
        if dirty {
            self.save_book();
        }
        let Some(due) = self.book.games.get(&self.rom_id).and_then(|b| b.label_due.clone()) else { return };
        let agreed = self.book.games.get(&self.rom_id).map(|b| b.md5.clone());
        // Owed for other bytes than both sides have: that upload never landed. Nothing to label, nothing to retry.
        if agreed.as_ref() != Some(&due.0) || self.send_label(id, due.1) {
            if let Some(b) = self.book.games.get_mut(&self.rom_id) {
                b.label_due = None;
            }
            self.save_book();
        }
    }

    /// Puts the play time label on RomM's version `id`, beside the labels it has (the player's own stay). True when
    /// RomM took it (or keeps no labels: nothing to retry).
    fn send_label(&self, id: u64, time: u64) -> bool {
        if !self.active() || self.ctx.gate.ticket() != Some(self.ticket) {
            return false;
        }
        let url = api(self.ctx.server, &format!("/api/saves?rom_id={}", self.rom_id));
        let a = self.ctx.net.call("GET", &url, Some(self.ctx.token), None);
        if a.status != 200 {
            return false;
        }
        let list: Vec<serde_json::Value> = serde_json::from_slice(&a.body).unwrap_or_default();
        let Some(row) = list.iter().find(|r| r["id"].as_u64() == Some(id)) else { return true };
        let Some(old) = row.get("labels").and_then(|l| l.as_array()) else { return true };
        let mut labels: Vec<String> = old.iter().filter_map(|l| l.as_str()).filter(|l| !l.starts_with(PLAYED)).map(str::to_string).collect();
        labels.push(format!("{PLAYED}{}", iso_utc(time)));
        let body = serde_json::json!({ "labels": labels }).to_string();
        if !self.active() || self.ctx.gate.ticket() != Some(self.ticket) {
            return false;
        }
        let put = self.ctx.net.call("PUT", &api(self.ctx.server, &format!("/api/saves/{id}/labels")), Some(self.ctx.token), Some(&body));
        (200..300).contains(&put.status) || put.status == 404 || put.status == 405
    }

    /// RomM couldn't be asked or a step broke off: a save that changed here waits for the next sync (one that didn't
    /// change has nothing to wait for).
    fn wait(&mut self, o: Outcome) -> Outcome {
        if let Some((_, _, m, _)) = &self.local {
            let base = self.book.games.entry(self.rom_id).or_default();
            // Nothing goes up before the player chose.
            base.waiting = base.conflict.is_none() && (*m != base.md5 || base.owes(m));
            self.save_book();
        }
        o
    }

    fn from(&self, s: &ServerSave) -> Option<String> {
        if self.stop.load(Ordering::Acquire) { return None; }
        if let Some(d) = s.device.as_deref() {
            if Some(d) == self.ctx.device_id {
                return None;
            }
            if let Some(name) = device_name(self.ctx.net, self.ctx.server, self.ctx.token, d, self.ctx.device_id) {
                return Some(name);
            }
        }
        self.device_name_hint.clone()
    }

    /// Writes on this Pocket go through here: only while no game started since the sync began, and the sync is still
    /// wanted (the switch, the pairing: asked again, a download can take long).
    fn write<T>(&self, f: impl FnOnce() -> T) -> Result<T, Outcome> {
        let _one = self.wake.then(|| ONE.lock().unwrap_or_else(|e| e.into_inner()));
        if !self.active() {
            return Err(Outcome::Same);
        }
        self.ctx.gate.write(self.ticket, f).ok_or(Outcome::Late)
    }

    /// RomM's save in place of ours (ours kept first by `install`), only while no game runs.
    fn fetch(&mut self, s: &ServerSave) -> Result<(), Outcome> {
        let apart = self.local.is_some();
        self.fetch_noting(s, apart)
    }

    fn fetch_noting(&mut self, s: &ServerSave, apart: bool) -> Result<(), Outcome> {
        // An upload may be missing in the notes: only what surely comes from elsewhere replaces the save here unasked.
        if self.local.is_some() && self.late.lost && self.late.can_be_ours(s, self.ctx.device_id) {
            if let Some(o) = self.ask(s, Why::LateUpload) {
                return Err(o);
            }
        }
        // Keep the old binding until installation succeeds. A retry must still compare times after a rescan,
        // even if RomM has the agreed bytes. The aside and install notes follow the save line across the rename.

        // This Pocket's Continue state is newer play than both its battery save and RomM's: putting RomM's save in would
        // set that moment aside where Continue doesn't see it. RomM's is kept here instead, said once.
        let battery = self.local.as_ref().map(|(_, _, _, t)| *t);
        if let Some(c) = self.place.continue_time().filter(|c| battery.is_none_or(|b| *c > b) && ours_newer(*c, s.time())) {
            let _ = c;
            if self
                .book
                .games
                .get(&self.rom_id)
                .filter(|b| !needs_new_base(b, &self.target))
                .and_then(|b| b.aside.as_ref())
                == s.md5.as_ref()
            {
                // Kept aside already: nothing of the older battery save here is to go up either.
                if let Some(b) = self.book.games.get_mut(&self.rom_id).filter(|b| b.waiting) {
                    b.waiting = false;
                    self.save_book();
                }
                return Err(Outcome::Same);
            }
            let theirs = download(self.ctx, s, self.stop)?;
            let place = self.place;
            self.write(|| place.keep(&theirs))?.map_err(Outcome::Failed)?;
            let (channel_id, rom_file_id, snapshot_id) = self.target_binding();
            let base = self.book.games.entry(self.rom_id).or_default();
            if needs_new_base(base, &self.target) {
                *base = Base { channel_id, rom_file_id, snapshot_id, ..Base::default() };
            }
            base.aside = s.md5.clone();
            // The battery save here is older than RomM's: nothing of it is to go up (the next in-game save will).
            base.waiting = false;
            self.save_book();
            return Err(Outcome::KeptAside);
        }
        let head = Remote::of(s, &self.target);
        self.replace(s, head, apart)
    }

    /// RomM's version `s` in place of the save here. `head`: RomM's newest, which both sides agree on afterwards, also
    /// when `s` is an older one.
    fn replace(&mut self, s: &ServerSave, head: Remote, apart: bool) -> Result<(), Outcome> {
        let bytes = download(self.ctx, s, self.stop)?;
        let cant_write = || Outcome::Failed(Failure::CantWrite.words());
        if !self.hand_over().is_empty() {
            return Err(cant_write());
        }
        let place = self.place;
        // An older version comes in: RomM's newest is kept here as well, and read last. RomM 5.4 takes that one for the one
        // this Pocket knows, so what is played on goes over it and over nothing newer.
        if head.save_id != s.id {
            let newest = download(self.ctx, &head.save(), self.stop)?;
            self.write(|| place.keep(&newest))?.map_err(Outcome::Failed)?;
        }
        let at = op::path(self.ctx.data_dir, self.rom_id, place);
        let mut op = op::Op {
            owner: self.owner.clone(),
            from: self.local_md5().map(str::to_string),
            to: crate::md5::hex(&bytes),
            base: head,
            prior: self.agreement(),
            apart,
            at: s.time(),
            files: place.files(),
            parks: Vec::new(),
            placed: false,
        };
        let still = || self.unchanged();
        self.write(|| {
            let done = place.install_noted(&bytes, s.time(), &still, &mut |parks| {
                op.parks = parks;
                op.write(&at)
            });
            match &done {
                Ok(()) => {
                    // When this doesn't reach the card, the bytes in place say it as well.
                    op.placed = true;
                    let _ = op.write(&at);
                    if let Some(result) = self.installed {
                        // Publish under the gate, before close() can return to the launcher.
                        *result.lock().unwrap_or_else(|e| e.into_inner()) = Some(op.said());
                    }
                }
                Err(PlaceError::Unsure(_)) => {}
                Err(_) => op::done(&at),
            }
            done
        })?
        .map_err(|e| match e {
            PlaceError::Changed => Outcome::Late,
            e => Outcome::Failed(e.words()),
        })?;
        if self.finish(&op, &at) || !self.active() { Ok(()) } else { Err(cant_write()) }
    }

    fn agreement(&self) -> Option<(String, u64)> {
        self.book.games.get(&self.rom_id).filter(|b| !b.md5.is_empty()).map(|b| (b.md5.clone(), b.id))
    }

    /// The book's part of a replacement: both sides agree on RomM's head of that time ([`op::Op::base`]). A book that went
    /// on since, or is another account's, stays as it is. False: not certainly on the card, the note stays.
    fn finish(&mut self, op: &op::Op, at: &Path) -> bool {
        if op.owner == self.owner {
            if self.agreement() == op.prior {
                let posts = self.hand_over();
                let answered = self.book.games.get(&self.rom_id).and_then(|b| b.answered);
                let b = op.base.clone();
                let mut agreed = Base {
                    chosen: op.to != b.md5,
                    md5: b.md5,
                    id: b.save_id,
                    channel_id: b.channel_id,
                    rom_file_id: b.rom_file_id,
                    snapshot_id: b.snapshot_id,
                    answered,
                    ..Base::default()
                };
                agreed.set_posts(posts);
                self.book.games.insert(self.rom_id, agreed);
                self.book.synced_at = now_secs();
            }
            // Also when the book says so already: an earlier write of it may never have been confirmed.
            if !self.commit_book(true) {
                return false;
            }
        }
        op::done(at);
        true
    }

    /// Why RomM's version `s` isn't decided on without the player. `apart`: the save here changed too.
    fn why_ask(&self, s: &ServerSave, apart: bool) -> Option<Why> {
        self.local.as_ref()?;
        if self.is_late(s) {
            return Some(Why::LateUpload);
        }
        (apart && self.entry().is_some_and(|b| b.chosen)).then_some(Why::Other)
    }

    /// Whether `s` is an older upload of this Pocket that arrived after another save took its place here.
    fn is_late(&self, s: &ServerSave) -> bool {
        self.late.is_one(s, self.ctx.device_id)
    }

    /// The save here was chosen over a version of RomM's, and `s` isn't that very version any more, whatever its bytes.
    fn moved_since_choice(&self, s: &ServerSave) -> bool {
        let snapshot = self.target_binding().2;
        self.entry().is_some_and(|b| b.chosen && (b.id != s.id || b.snapshot_id != snapshot))
    }

    /// The version of RomM's the player chooses from: its newest, or the newest from elsewhere below this Pocket's own late
    /// upload. None: nothing there that isn't here already.
    fn their_side(&self, head: &ServerSave) -> Result<Option<Remote>, Failure> {
        let base = self.entry().filter(|b| !b.md5.is_empty());
        // What a choice was made against is still another save than the one here.
        let known = |m: &str| base.is_some_and(|b| b.md5 == m && !b.chosen) || self.local_md5() == Some(m);
        let late = self.is_late(head);
        if !late && head.md5.as_deref().is_some_and(|m| !known(m)) {
            return Ok(Some(Remote::of(head, &self.target)));
        }
        let a = self.ctx.net.call("GET", &api(self.ctx.server, &format!("/api/saves?rom_id={}", self.rom_id)), Some(self.ctx.token), None);
        if let Some(f) = a.failure() {
            return Err(f);
        }
        let rows: Vec<serde_json::Value> = serde_json::from_slice(&a.body).map_err(|_| Failure::NotRomm)?;
        let (channel, rom_file_id, _) = self.target_binding();
        let below = rows
            .into_iter()
            .filter_map(|r| serde_json::from_value::<SaveJson>(r).ok())
            .filter(|r| match &channel {
                Some(c) => r.channel_id.as_deref().is_some_and(|id| id.eq_ignore_ascii_case(c)),
                None => is_active_slot(r.slot.as_deref()),
            })
            .filter(|r| r.missing_from_fs != Some(true) && r.file_size_bytes != Some(0) && base.is_none_or(|b| r.id > b.id))
            .filter_map(|r| {
                let updated = r.updated_at.as_deref().and_then(parse_time)?;
                Some(ServerSave { id: r.id, played: played_label(&r.labels), md5: Some(parse_md5(r.content_hash)?), size: r.file_size_bytes.unwrap_or(0), updated, device: r.origin_device_id })
            })
            .filter(|v| v.md5.as_deref().is_some_and(|m| !known(m)) && !self.is_late(v))
            .max_by_key(|v| (v.updated, v.id));
        Ok(match below {
            Some(v) => Some(Remote { snapshot_id: None, channel_id: channel, rom_file_id, ..Remote::of(&v, &self.target) }),
            None => late.then(|| Remote::of(head, &self.target)),
        })
    }

    /// Leaves the choice to the player: noted in the book with RomM's newest as it is now, nothing goes up or comes down.
    /// None: RomM has nothing to choose any more.
    fn ask(&mut self, head: &ServerSave, why: Why) -> Option<Outcome> {
        let remote = match self.their_side(head) {
            Ok(remote) => remote?,
            Err(f) => return Some(self.wait(Outcome::Waiting(f))),
        };
        let open = self.entry().and_then(|b| b.conflict.as_ref()).map(|c| c.since);
        // An open choice's own upload keeps its place in the book: its arrival is the answer.
        if open.is_none() {
            if !self.hand_over().is_empty() {
                return Some(Outcome::Failed(Failure::CantWrite.words()));
            }
            if let Some(b) = self.book.games.get_mut(&self.rom_id) {
                b.set_posts(Vec::new());
                b.label_due = None;
            }
        }
        let (channel_id, rom_file_id, snapshot_id) = self.target_binding();
        let conflict = Conflict { why, remote, head: Remote::of(head, &self.target), since: open.unwrap_or_else(now_secs) };
        let b = self.book.games.entry(self.rom_id).or_default();
        if needs_new_base(b, &self.target) {
            *b = Base { channel_id, rom_file_id, snapshot_id, ..Base::default() };
        }
        b.waiting = false;
        b.conflict = Some(Box::new(conflict));
        Some(Outcome::Failed(if self.save_book() { TWO_SAVES.into() } else { Failure::CantWrite.words() }))
    }

    fn drop_conflict(&mut self) {
        if self.book.games.get_mut(&self.rom_id).is_some_and(|b| b.conflict.take().is_some()) {
            self.save_book();
        }
    }

    /// Right before a write: still wanted (the switch can go off while Syncthing is asked to hold still), and the save
    /// is still the one this sync decided on (a restore from Older saves, or Syncthing, may have changed it meanwhile:
    /// then nothing is written, the next sync decides anew).
    fn unchanged(&self) -> Result<(), String> {
        if !self.active() {
            return Err(CHANGED.into());
        }
        let now = self.place.read().map_err(|e| e.to_string())?.filter(|(b, _)| !is_blank(b)).map(|(b, _)| crate::md5::hex(&b));
        if now != self.local.as_ref().map(|(_, _, m, _)| m.clone()) {
            return Err(CHANGED.into());
        }
        Ok(())
    }

    /// Before ours goes over RomM's version: kept here when this place keeps no earlier versions of its own.
    fn keep_theirs(&mut self, s: &ServerSave) -> Result<(), Outcome> {
        if self.place.keeps_history() {
            return Ok(());
        }
        let theirs = download(self.ctx, s, self.stop)?;
        let place = self.place;
        match self.write(|| place.keep(&theirs))? {
            Ok(()) => Ok(()),
            Err(why) => Err(Outcome::Failed(why)),
        }
    }

    /// Ours up; RomM's newest is checked to be ours after (a RomM that takes the bytes but leaves another version on
    /// top, as 5.0 does for bytes it had already, would otherwise give that one back next time as "changed there").
    /// For RomM 5.5+ channels, pushes atomically to `POST /api/snapshots` and verifies the exact channel UUID's `current`.
    fn send(&mut self) -> Sent {
        if !self.active() {
            return Sent::Failed(Failure::Stopped);
        }
        // Nothing goes up once a game started since this sync began (it may be saving a newer one right now).
        if self.ctx.gate.ticket() != Some(self.ticket) {
            return Sent::Late;
        }
        if self.channel_is_hardcore() {
            return Sent::HardcoreProtected;
        }
        // The battery save's own time goes on RomM, never a Continue state's (that play is not in these bytes).
        let Some((bytes, _, md5, time)) = &self.local else { return Sent::Failed(Failure::Gone) };
        let time = *time;
        let (bytes, md5) = (bytes.clone(), md5.clone());
        let (channel_id, rom_file_id, _) = self.target_binding();
        if self.entry().is_none() && !self.hand_over().is_empty() {
            return Sent::Failed(Failure::CantWrite);
        }
        let base = self.book.games.entry(self.rom_id).or_default();
        if needs_new_base(base, &self.target) {
            *base = Base::default();
        }
        base.channel_id = channel_id;
        base.rom_file_id = rom_file_id;
        let post = Post { md5: md5.clone(), device: self.ctx.device_id.map(str::to_string) };
        let mut posts = base.open_posts();
        posts.push(post.clone());
        base.set_posts(posts);
        if base.md5 == md5 {
            base.to_send = Some(md5.clone());
        }
        base.label_due = (time >= CLOCK_SET).then(|| (md5.clone(), time));
        let (sent, open) = if !self.save_book() {
            (Sent::Failed(Failure::CantWrite), false)
        } else if self.stop.load(Ordering::Acquire) {
            (Sent::Late, false)
        } else {
            self.post(&bytes, &md5)
        };
        if !open {
            // Just this one: an earlier upload of the same bytes has no answer by this.
            if let Some(b) = self.book.games.get_mut(&self.rom_id) {
                let mut posts = b.open_posts();
                if let Some(i) = posts.iter().rposition(|p| *p == post) {
                    posts.remove(i);
                }
                b.set_posts(posts);
                if let Sent::Kept(id) = sent {
                    b.answered = b.answered.max(Some(id));
                }
            }
            if !matches!(sent, Sent::Kept(_)) {
                self.save_book();
            }
        }
        sent
    }

    /// The request of [`Run::send`], and whether it may still arrive: true without a clear answer, and when RomM took it but
    /// couldn't be asked what is on top.
    fn post(&mut self, bytes: &[u8], md5: &str) -> (Sent, bool) {
        let checked = |sent: Sent| {
            let open = matches!(sent, Sent::Failed(_) | Sent::Behind);
            (sent, open)
        };
        let refused = |sent: Sent| {
            let open = matches!(&sent, Sent::Failed(f) if *f != Failure::CantWrite);
            (sent, open)
        };
        let ready = || self.active() && self.ctx.gate.ticket() == Some(self.ticket);
        match self.target.clone() {
            SyncTarget::Channel { channel_id, rom_file_id, is_physical, expected_current_id, user_id, existing_channel_ids, .. } => {
                let (post_cid, creating_channel) = match channel_id.as_deref() {
                    Some(existing) => (Some(existing.to_string()), false),
                    None => {
                        let uid = match user_id {
                            Some(id) => Some(id),
                            None => match query_current_user_id(self.ctx.net, self.ctx.server, self.ctx.token) {
                                Ok(u) => u,
                                Err(f) => return (Sent::Failed(f), false),
                            },
                        };
                        let det = uid
                            .map(|u| deterministic_default_channel_id(u, self.rom_id, rom_file_id, is_physical))
                            .filter(|cand| !existing_channel_ids.iter().any(|e| e.eq_ignore_ascii_case(cand)));
                        (det, true)
                    }
                };
                match upload_snapshot(
                    self.ctx,
                    self.rom_id,
                    post_cid.as_deref(),
                    creating_channel,
                    rom_file_id,
                    is_physical,
                    expected_current_id,
                    &self.place.name(),
                    bytes,
                    md5,
                    &ready,
                ) {
                    Ok((save_id, snapshot_id, returned_cid)) => {
                        checked(match read_slot_state(
                            self.ctx.net,
                            self.ctx.server,
                            self.ctx.token,
                            self.rom_id,
                            self.rom_file,
                            Some(&returned_cid),
                            true,
                            self.stop,
                        ) {
                            Err(_) if self.stop.load(Ordering::Acquire) => {
                                if let SyncTarget::Channel { channel_id, expected_current_id, .. } = &mut self.target {
                                    *channel_id = Some(returned_cid);
                                    *expected_current_id = Some(snapshot_id);
                                }
                                Sent::Kept(save_id)
                            }
                            Ok(st) if creating_channel && st.duplicate_default_channel => {
                                println!(
                                    "romm: first snapshot push for game {} saw a parallel default channel; waiting to reconcile on next sync",
                                    self.rom_id
                                );
                                Sent::Behind
                            }
                            Ok(st)
                                if st.problem.is_none()
                                    && st.save.as_ref().is_some_and(|n| n.md5.as_deref() == Some(md5)) =>
                            {
                                let cur_save_id = st.save.as_ref().map_or(save_id, |n| n.id.max(save_id));
                                let cur_snap_id = match &st.target {
                                    SyncTarget::Channel { expected_current_id: Some(sid), .. } => (*sid).max(snapshot_id),
                                    _ => snapshot_id,
                                };
                                if let SyncTarget::Channel { channel_id: cid, expected_current_id: cur_id, .. } = &mut self.target {
                                    *cid = Some(returned_cid);
                                    *cur_id = Some(cur_snap_id);
                                }
                                Sent::Kept(cur_save_id)
                            }
                            Ok(_) => Sent::NotOnTop,
                            Err(f) => Sent::Failed(f),
                        })
                    }
                    Err(other) => refused(other),
                }
            }
            SyncTarget::Legacy { upload_slot } => {
                match upload_legacy(self.ctx, self.rom_id, upload_slot, &self.place.name(), bytes, md5, &ready) {
                    Sent::Kept(id) => checked(match read_slot_state(self.ctx.net, self.ctx.server, self.ctx.token, self.rom_id, self.rom_file, None, false, self.stop) {
                        Ok(st)
                            if st.problem.is_none()
                                && matches!(st.target, SyncTarget::Legacy { .. })
                                && st.save.as_ref().is_some_and(|n| n.md5.as_deref() == Some(md5)) =>
                        {
                            Sent::Kept(st.save.unwrap().id.max(id))
                        }
                        Ok(_) => Sent::NotOnTop,
                        Err(_) if self.stop.load(Ordering::Acquire) => Sent::Kept(id),
                        Err(f) => Sent::Failed(f),
                    }),
                    other => refused(other),
                }
            }
        }
    }

    /// RomM keeps another version on top: said once as a save that didn't sync, and no longer counted as waiting. That ours
    /// was decided for stays noted ([`Base::to_send`]), so the version on top never comes down as the only change.
    fn not_on_top(&mut self) -> Outcome {
        let posts = self.hand_over();
        if let Some(b) = self.book.games.get_mut(&self.rom_id) {
            b.waiting = false;
            b.set_posts(posts);
            b.label_due = None;
        }
        self.save_book();
        Outcome::Failed(NOT_ON_TOP.into())
    }

    /// A step that didn't finish: a save that changed here waits for the next sync.
    fn settle(&mut self, o: Outcome) -> Outcome {
        match o {
            // Asking again changes nothing there: no promise of a next sync.
            Outcome::Failed(ref why) if why == NOT_ON_TOP => o,
            Outcome::Late | Outcome::Failed(_) => self.wait(o),
            o => o,
        }
    }

    /// Played apart: the newer save wins on both sides, the other is kept on this Pocket (see the module's words).
    fn apart(&mut self, s: &ServerSave) -> Outcome {
        let Some((_, time, md5, _)) = self.local.clone() else { return Outcome::Same };
        if let Some(o) = self.why_ask(s, true).and_then(|why| self.ask(s, why)) {
            return o;
        }
        // A first meeting (this Pocket never agreed with RomM on this game at all): RomM's save is the one the other
        // Pockets play on, it comes, and the save here is kept (a save made before pairing, or a core's empty memory
        // card from a first start, never goes over it by its newer file time).
        //
        // Invariant: only a first meeting lets RomM's save win without comparing times, and either way nothing is lost
        // (the save here is kept by `install`, RomM keeps its versions). A save agreed on before for the very same
        // save line is no first meeting, even when RomM names that line differently now: the same channel UUID with
        // a new file ID, or any earlier channel or file of a game with one game file (a rescan or rehash that
        // unlinked the channel, the sole unlinked `default` channel taken as a fallback). There the newer save wins
        // and the other is kept, so a newer save here is never replaced by an older one from RomM. A base of another
        // disc of a game of several files is another save line: that disc's save never goes over this one's channel.
        let first = match self.book.games.get(&self.rom_id).filter(|b| !b.md5.is_empty()) {
            None => true,
            Some(b) => needs_new_base(b, &self.target),
        };
        if first || !ours_newer(time, s.time()) {
            let from = self.from(s);
            return match self.fetch(s) {
                Ok(()) => Outcome::KeptTheirs { from },
                Err(Outcome::Waiting(f)) => self.wait(Outcome::NotFetched(f)),
                Err(o) => o,
            };
        }
        if self.channel_is_hardcore() {
            return self.wait(Outcome::Failed(HARDCORE_CHANNEL.into()));
        }
        // Ours wins. RomM keeps every upload of the slot, but a server can be set to keep fewer: RomM's save is kept
        // here too before ours goes over it.
        let theirs = match download(self.ctx, s, self.stop) {
            Ok(b) => b,
            Err(o @ Outcome::Waiting(_)) => return self.wait(o),
            Err(o) => return o,
        };
        let place = self.place;
        match self.write(|| place.keep(&theirs)) {
            Err(o) => return o,
            Ok(Err(why)) => return Outcome::Failed(why),
            Ok(Ok(())) => {}
        }
        // Without `overwrite` (or with explicit `expected_current_id` on RomM 5.5+): only a save that arrived meanwhile
        // (or a skipped 0-byte / missing-from-disk ghost entry on legacy) makes RomM refuse (409).
        self.send_after_seen(md5, Outcome::KeptOurs)
    }
}

/// One game's sync: RomM's newest save and the one here compared with the last agreed version, then the step
/// ([`decide`]). Blocks: a worker's job.
pub fn sync_game(ctx: &Ctx, rom_id: u64, place: &dyn Place) -> Outcome {
    sync_game_for(ctx, rom_id, None, place)
}

/// One game's sync bound to `rom_file` (when the caller knows which file of a multi-file ROM is launched).
pub fn sync_game_for(ctx: &Ctx, rom_id: u64, rom_file: Option<&RomFileHint>, place: &dyn Place) -> Outcome {
    sync_game_report(ctx, rom_id, rom_file, place).outcome
}

/// Like [`sync_game_for`], also returning any unsynced saves seen on RomM outside the active sync head so manual sync
/// never claims "Up to date" when RomM holds saves that could not be pulled automatically.
pub fn sync_game_report(ctx: &Ctx, rom_id: u64, rom_file: Option<&RomFileHint>, place: &dyn Place) -> SyncReport {
    sync_report(ctx, rom_id, rom_file, place, false, &AtomicBool::new(false), None)
}

/// Result available as soon as the gate closes, even if the worker has
/// not yet finished writing the book or sent its message.
#[derive(Default)]
pub struct LaunchSave {
    pub stop: AtomicBool,
    installed: Mutex<Option<Outcome>>,
}

impl LaunchSave {
    pub fn outcome(&self, reply: Option<Outcome>) -> Outcome {
        reply.or_else(|| self.installed.lock().unwrap_or_else(|e| e.into_inner()).clone()).unwrap_or(Outcome::Late)
    }
}

/// The launcher's stop flag never revokes permission to record a completed save.
pub fn sync_launch(
    ctx: &Ctx, rom_id: u64, rom_file: Option<&RomFileHint>, place: &dyn Place,
    launch: &LaunchSave,
) -> SyncReport {
    sync_report(ctx, rom_id, rom_file, place, false, &launch.stop, Some(&launch.installed))
}

/// A launch may start its own sync while a wake request is still in flight.
/// Its cancellation survives the end of the game and invalidates late replies.
pub fn sync_wake(ctx: &Ctx, rom_id: u64, rom_file: Option<&RomFileHint>, place: &dyn Place, pass: &Wake) -> SyncReport {
    sync_report(ctx, rom_id, rom_file, place, true, &pass.cancelled, None)
}

/// What an ended replacement of the save left for this sync.
enum Left {
    Nothing,
    /// Finished now: what came, said unless this sync has more to say.
    Came(Outcome),
    /// Only the player can say what goes on; the note that says so.
    Unclear(PathBuf),
}

/// The start of a sync or a choice, under the one-sync lock: an earlier replacement of this save finished or taken back,
/// then the save, the book and the notes of late uploads read. Err: nothing to do now, and why.
fn begin<'a>(
    ctx: &'a Ctx<'a>, rom_id: u64, rom_file: Option<&'a RomFileHint>, place: &'a dyn Place, stop: &'a AtomicBool,
    installed: Option<&'a Mutex<Option<Outcome>>>, _one: &std::sync::MutexGuard<'_, ()>,
) -> Result<(Run<'a>, Left), Outcome> {
    if stop.load(Ordering::Acquire) || !(ctx.wanted)() {
        return Err(Outcome::Same);
    }
    // A game runs (or is starting): nothing now; the save comes or goes with the next sync.
    let Some(ticket) = ctx.gate.ticket() else { return Err(Outcome::Late) };
    let at = op::path(ctx.data_dir, rom_id, place);
    let found = match op::settle(&at, &|| place.read()) {
        op::Found::Open(why) => return Err(if why == CHANGED { Outcome::Late } else { Outcome::Failed(why) }),
        found => found,
    };
    let local = match place.read() {
        // An empty file, or one all of one byte (a cartridge's blank memory a core wrote at the first start), is no save.
        Ok(Some((b, _))) if is_blank(&b) => None,
        Ok(Some((b, t))) => {
            let m = crate::md5::hex(&b);
            Some((b, t, m, t))
        }
        Ok(None) => None,
        Err(e) => return Err(Outcome::Failed(e.to_string())),
    };
    let book = Book::open(ctx.data_dir).map_err(Outcome::Failed)?;
    let owner = late::owner(ctx.data_dir, ctx.server);
    let late = late::Late::load(ctx.data_dir, &owner, rom_id).map_err(Outcome::Failed)?;
    let mut run = Run {
        wake: false,
        expected: None,
        stop,
        installed,
        ctx,
        rom_id,
        rom_file,
        place,
        book,
        local,
        ticket,
        target: SyncTarget::Legacy { upload_slot: SLOT },
        device_name_hint: None,
        owner,
        late,
    };
    let left = match found {
        op::Found::Placed(op) => {
            if !run.finish(&op, &at) {
                return Err(Outcome::Failed(Failure::CantWrite.words()));
            }
            Left::Came(op.said())
        }
        op::Found::Unclear => Left::Unclear(at),
        _ => Left::Nothing,
    };
    Ok((run, left))
}

fn sync_report(
    ctx: &Ctx, rom_id: u64, rom_file: Option<&RomFileHint>, place: &dyn Place,
    wake: bool, stop: &AtomicBool, installed: Option<&Mutex<Option<Outcome>>>,
) -> SyncReport {
    let report = sync_pass(ctx, rom_id, rom_file, place, wake, stop, installed);
    note_settled(ctx, rom_id, &report.outcome, stop);
    report
}

/// After a book that couldn't be made out: this game's save is decided again, or its choice is in the book again.
fn note_settled(ctx: &Ctx, rom_id: u64, outcome: &Outcome, stop: &AtomicBool) {
    // Asked without the lock first: a start doesn't wait for another game's sync here.
    let settled = if Book::path(ctx.data_dir).exists() {
        Book::load(ctx.data_dir).settled.is_none_or(|s| s.contains(&rom_id))
    } else {
        !late::has_damaged_book(ctx.data_dir)
    };
    if settled {
        return;
    }
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    if stop.load(Ordering::Acquire) || !(ctx.wanted)() {
        return;
    }
    let Ok(mut book) = Book::open(ctx.data_dir) else { return };
    let decided = match outcome {
        Outcome::Same | Outcome::Fetched { .. } | Outcome::Sent | Outcome::KeptOurs | Outcome::KeptTheirs { .. } | Outcome::KeptAside => true,
        Outcome::Waiting(_) | Outcome::NotFetched(_) | Outcome::Failed(_) | Outcome::Late => book.conflict(rom_id).is_some(),
    };
    if decided && book.settled.as_mut().is_some_and(|s| s.insert(rom_id)) {
        if let Err(e) = book.save(ctx.data_dir) {
            eprintln!("romm: the save book couldn't be written: {e}");
        }
    }
}

fn sync_pass(
    ctx: &Ctx, rom_id: u64, rom_file: Option<&RomFileHint>, place: &dyn Place,
    wake: bool, stop: &AtomicBool, installed: Option<&Mutex<Option<Outcome>>>,
) -> SyncReport {
    let plain = |outcome: Outcome| SyncReport { outcome, unsynced: UnsyncedSaves::None };
    let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    if !wake {
        ctx.gate.cancel_wake();
    }
    let (mut run, left) = match begin(ctx, rom_id, rom_file, place, stop, installed, &one) {
        Ok(begun) => begun,
        Err(o) => return plain(o),
    };
    let stored_base = run.book.games.get(&rom_id).cloned().filter(|b| !b.md5.is_empty());
    let base_has_channel = stored_base.as_ref().is_some_and(|b| b.channel_id.is_some());
    // Regular syncs stay serialized. A wake pass takes the same lock again
    // only for local commits, checking cancellation under the lock each time.
    run.wake = wake;
    run.expected = run.book.games.get(&rom_id).cloned();
    let _one = (!wake).then_some(one);
    let state = match read_slot_state(ctx.net, ctx.server, ctx.token, rom_id, rom_file, None, base_has_channel, stop) {
        Ok(s) => s,
        Err(f) => return plain(run.wait(Outcome::Waiting(f))),
    };
    if stop.load(Ordering::Acquire) || (wake && !(ctx.wanted)()) {
        return plain(Outcome::Late);
    }
    let unsynced = state.unsynced;
    run.target = state.target;
    run.device_name_hint = state.device_name_hint;
    if let Some(SlotProblem::UnusableCurrent(why)) = state.problem {
        return plain(run.settle(Outcome::Failed(why)));
    }
    let server = state.save;
    // A save without RomM's MD5 can't be compared or checked whole: left alone, nothing written either way.
    if server.as_ref().is_some_and(|s| s.md5.is_none()) {
        return plain(run.settle(Outcome::Failed("RomM gives no checksum for this save".into())));
    }
    // Only adopt the stored base when it belongs to this same channel/file (or was an unbound ROM-wide base).
    let other_disc_base = stored_base.as_ref().is_some_and(|b| b.rom_file_id.is_some() && !base_matches_target(b, &run.target));
    // A lost reply (including a concurrent launch that saw 409) can leave
    // RomM one upload ahead of our book. Compare against that upload even
    // when the game already saved again and the local clock is behind.
    let mut base = stored_base.filter(|b| base_matches_target(b, &run.target));
    if let Some(s) = &server {
        let pending = run.book.games.get(&rom_id).is_some_and(|b| s.md5.as_ref().is_some_and(|m| b.uploading.contains(m)));
        let mut unsaved = run.landed(s);
        if let (Some(b), Some(md5)) = (run.book.games.get(&rom_id), &s.md5) {
            let pending = pending || b.label_due.as_ref().is_some_and(|(hash, _)| hash == md5);
            if pending && *md5 != b.md5 && base_matches_target(b, &run.target) {
                let open = b.open_posts();
                run.agree(md5.clone(), s.id, open);
                base = run.book.games.get(&rom_id).cloned();
                unsaved = false;
            }
        }
        if unsaved {
            run.save_book();
        }
    }
    let local_md5 = run.local.as_ref().map(|(_, _, m, _)| m.clone());
    // Switching to another disc that has no save on RomM yet must never push the previous disc's local save into the
    // new disc's empty channel: leave both untouched until the new disc has its own agreed baseline.
    if other_disc_base && server.is_none() && local_md5.is_some() {
        return plain(Outcome::Same);
    }
    // What the last replacement left unclear, and an open choice: with a save on both sides that differ, nothing moves.
    if let Left::Unclear(at) = &left {
        let differ = server.as_ref().filter(|s| local_md5.is_some() && s.md5 != local_md5);
        let asked = differ.and_then(|s| run.ask(s, Why::Unfinished));
        if asked.as_ref().is_none_or(|o| *o == Outcome::Failed(TWO_SAVES.into())) {
            op::answered(at);
        }
        if let Some(o) = asked {
            return plain(o);
        }
    }
    if let Some(c) = run.entry().and_then(|b| b.conflict.clone()) {
        let asked = match server.as_ref().filter(|s| local_md5.is_some() && s.md5 != local_md5) {
            Some(s) if c.head.is(&Remote::of(s, &run.target)) => Some(Outcome::Failed(TWO_SAVES.into())),
            Some(s) => run.ask(s, c.why),
            None => None,
        };
        match asked {
            Some(o) => return plain(o),
            None => run.drop_conflict(),
        }
    }
    let o = match (decide(local_md5.as_deref(), base.as_ref(), server.as_ref()), server) {
        (Step::Nothing, Some(s)) => {
            // RomM's version was being put in place when the last sync stopped (a power cut): it is here now, and said.
            let noted = run
                .book
                .games
                .get(&rom_id)
                .filter(|b| !needs_new_base(b, &run.target))
                .and_then(|b| b.installing.clone());
            if let (Some((m, apart)), Some(l)) = (noted, &local_md5) {
                if *l == m {
                    run.agreed(m, s.id);
                    return plain(if apart { Outcome::KeptTheirs { from: None } } else { Outcome::Fetched { from: None } });
                }
            }
            match (local_md5, &base) {
                // The same on both sides, but not what the book says they agreed on (an upload whose answer broke
                // off): agreed now, so an old agreement never decides later.
                (Some(m), Some(b)) if b.md5 != m => run.agreed(m, s.id),
                // The same as agreed: it stays as it was (and binds an adopted ROM-wide base to this channel/file).
                (_, Some(_)) => run.unchanged_both(s.id),
                // The same bytes on both sides, never agreed before: agreed now.
                (Some(m), None) => run.agreed(m, s.id),
                (None, None) => {}
            }
            Outcome::Same
        }
        // Nothing anywhere (a first save that waited, removed since): nothing waits or is kept aside any more.
        (Step::Nothing, None) => {
            let posts = run.hand_over();
            if let Some(b) = run.book.games.get_mut(&rom_id).filter(|b| b.waiting || !b.uploading.is_empty() || b.label_due.is_some() || b.aside.is_some()) {
                b.waiting = false;
                b.set_posts(posts);
                b.label_due = None;
                b.aside = None;
                run.save_book();
            }
            Outcome::Same
        }
        (Step::Fetch, Some(s)) => {
            if let Some(o) = run.why_ask(&s, false).and_then(|why| run.ask(&s, why)) {
                o
            } else {
                let from = run.from(&s);
                match run.fetch(&s) {
                    Ok(()) => Outcome::Fetched { from },
                    Err(Outcome::Waiting(f)) => run.wait(Outcome::NotFetched(f)),
                    Err(o) => o,
                }
            }
        }
        (Step::Send, s) => {
            if let Some(o) = s.as_ref().filter(|s| run.moved_since_choice(s)).and_then(|s| run.ask(s, Why::Other)) {
                o
            } else if run.channel_is_hardcore() {
                run.wait(Outcome::Failed(HARDCORE_CHANNEL.into()))
            } else {
                match s.as_ref().filter(|s| base.as_ref().is_some_and(|b| s.md5.as_deref() == Some(b.md5.as_str()))).map(|s| run.keep_theirs(s)) {
                    Some(Err(o @ Outcome::Waiting(_))) => run.wait(o),
                    Some(Err(o)) => o,
                    _ => match run.send() {
                        Sent::Kept(id) => {
                            run.agreed(local_md5.unwrap_or_default(), id);
                            Outcome::Sent
                        }
                        Sent::HardcoreProtected => run.wait(Outcome::Failed(HARDCORE_CHANNEL.into())),
                        // Native RomM 5.5+ snapshot push got HTTP 409: another client updated the channel head
                        // between our check and commit. Keep our local save waiting so the next sync re-reads
                        // and compares against the new current without displacing it.
                        Sent::Behind if run.is_channel_target() => {
                            println!("romm: snapshot push for game {rom_id} conflicted (HTTP 409); waiting for next sync");
                            run.wait(Outcome::Waiting(Failure::Server(409)))
                        }
                        // Legacy 409: RomM has a version this Pocket hasn't registered there. Its newest is the one we
                        // agreed on (RomM only doesn't know we have it): fetch it to register this device and retry
                        // without `overwrite=true`. Someone else saved meanwhile: played apart after all.
                        Sent::Behind if !run.active() => Outcome::Late,
                        Sent::Behind => match read_slot_state(ctx.net, ctx.server, ctx.token, rom_id, rom_file, None, base_has_channel, stop) {
                            Ok(st) if st.problem.is_some() => {
                                let SlotProblem::UnusableCurrent(why) = st.problem.unwrap();
                                Outcome::Failed(why)
                            }
                            Ok(st) if matches!(st.target, SyncTarget::Channel { .. }) => {
                                run.wait(Outcome::Waiting(Failure::Server(409)))
                            }
                            // Someone sent the very same bytes meanwhile: nothing to do.
                            Ok(st) if st.save.as_ref().is_some_and(|s| s.md5.is_some() && s.md5 == local_md5) => {
                                let s = st.save.unwrap();
                                run.target = st.target;
                                run.landed(&s);
                                run.agreed(local_md5.clone().unwrap_or_default(), s.id);
                                Outcome::Same
                            }
                            // The save here was chosen over exactly one version. RomM refusing it means that there is a newer
                            // word, also when its bytes are the same: the player has it.
                            Ok(st) if base.as_ref().is_some_and(|b| b.chosen) && st.save.as_ref().is_some_and(|s| s.md5.is_some()) => {
                                run.target = st.target;
                                run.device_name_hint = st.device_name_hint;
                                run.ask(&st.save.unwrap(), Why::Other).unwrap_or(Outcome::Late)
                            }
                            Ok(st) if st.save.as_ref().is_some_and(|s| base.as_ref().is_some_and(|b| s.md5.as_deref() == Some(b.md5.as_str()))) => {
                                run.target = st.target;
                                run.device_name_hint = st.device_name_hint;
                                run.resend(&st.save.unwrap())
                            }
                            Ok(SlotState { save: None, skipped_on_top, .. }) => {
                                if skipped_on_top {
                                    println!(
                                        "romm: save upload for game {rom_id} skipped after HTTP 409 (unusable empty or missing_from_fs entry on top of slot; refusing overwrite=true)"
                                    );
                                } else {
                                    println!("romm: save upload for game {rom_id} skipped after HTTP 409 conflict; waiting for next sync");
                                }
                                run.wait(Outcome::Waiting(Failure::Server(409)))
                            }
                            Ok(st) if st.save.as_ref().is_some_and(|s| s.md5.is_some()) => {
                                run.target = st.target;
                                run.device_name_hint = st.device_name_hint;
                                run.apart(&st.save.unwrap())
                            }
                            Ok(SlotState { save: Some(_), .. }) => Outcome::Failed("RomM gives no checksum for this save".into()),
                            Err(f) => run.wait(Outcome::Waiting(f)),
                        },
                        Sent::Late => Outcome::Late,
                        Sent::NotOnTop => run.not_on_top(),
                        Sent::Failed(f) => run.wait(Outcome::Waiting(f)),
                    },
                }
            }
        }
        (Step::Apart, Some(s)) => run.apart(&s),
        // `decide` gives no other pairs.
        _ => Outcome::Same,
    };
    let outcome = match (run.settle(o), left) {
        (Outcome::Same, Left::Came(came)) => came,
        (o, _) => o,
    };
    SyncReport {
        unsynced: if outcome == Outcome::Same { unsynced } else { UnsyncedSaves::None },
        outcome,
    }
}

impl Run<'_> {
    /// Uploads with `overwrite=false` (or explicit `expected_current_id` on RomM 5.5+) after `download(s)` already told
    /// RomM this Pocket has `s`. Never retries with `overwrite=true`: if a concurrent save or a skipped 0-byte /
    /// `missing_from_fs` ghost row still produces HTTP 409, the upload stays waiting rather than risking another device's save.
    fn send_after_seen(&mut self, md5: String, ok: Outcome) -> Outcome {
        match self.send() {
            Sent::Kept(id) => {
                self.agreed(md5, id);
                ok
            }
            Sent::HardcoreProtected => self.wait(Outcome::Failed(HARDCORE_CHANNEL.into())),
            Sent::Behind if self.is_channel_target() => {
                println!("romm: snapshot push for game {} conflicted (HTTP 409); waiting for next sync", self.rom_id);
                self.wait(Outcome::Waiting(Failure::Server(409)))
            }
            Sent::Behind if !self.active() => Outcome::Late,
            Sent::Behind => {
                if matches!(
                    read_slot_state(self.ctx.net, self.ctx.server, self.ctx.token, self.rom_id, self.rom_file, None, false, self.stop),
                    Ok(SlotState { skipped_on_top: true, .. })
                ) {
                    println!(
                        "romm: save upload for game {} skipped after HTTP 409 (unusable empty or missing_from_fs entry on top of slot; refusing overwrite=true)",
                        self.rom_id
                    );
                } else {
                    println!("romm: save upload for game {} skipped after HTTP 409 conflict; waiting for next sync", self.rom_id);
                }
                self.wait(Outcome::Waiting(Failure::Server(409)))
            }
            Sent::Late => Outcome::Late,
            Sent::NotOnTop => self.not_on_top(),
            Sent::Failed(f) => self.wait(Outcome::Waiting(f)),
        }
    }

    /// Ours over a version RomM has that this Pocket already has too.
    /// Fetching RomM's version tells RomM this Pocket has it; then ours goes with `overwrite=false` so a save that
    /// arrives meanwhile still makes RomM refuse instead of being overwritten.
    fn resend(&mut self, s: &ServerSave) -> Outcome {
        let md5 = self.local.as_ref().map(|(_, _, m, _)| m.clone()).unwrap_or_default();
        match download(self.ctx, s, self.stop) {
            Ok(_) => self.send_after_seen(md5, Outcome::Sent),
            Err(o @ Outcome::Waiting(_)) => self.wait(o),
            Err(o) => o,
        }
    }
}

// ---- the places ---------------------------------------------------------------------------------------------------

fn file_time(m: &std::fs::Metadata) -> u64 {
    m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs())
}

/// The lock of the game whose names start with `base`, for as long as its save is compared, kept and replaced. The player
/// holds it while it plays, an import until it is done.
fn hold_game(base: &Path) -> Result<crate::save_copy::GameLock, String> {
    use crate::moments::outside;
    match outside::lock_soon(&outside::data_dir(), base) {
        Ok(Some(lock)) => Ok(lock),
        Ok(None) => Err(CHANGED.into()),
        Err(e) if crate::save_import::ImportPending::of(&e).is_some() => Err(CHANGED.into()),
        Err(e) => Err(e.to_string()),
    }
}

fn set_file_time(path: &Path, t: u64) {
    if t >= CLOCK_SET {
        if let Ok(f) = std::fs::File::options().write(true).open(path) {
            let _ = f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(t));
        }
    }
}

fn read_file(path: &Path) -> std::io::Result<Option<(Vec<u8>, u64)>> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
        Ok(m) if !m.is_file() => Err(std::io::Error::other("the save is not a plain file")),
        // A file this big is no battery save: never read into memory.
        Ok(m) if m.len() > MAX_SAVE => Err(std::io::Error::other("the save is too big to be a battery save")),
        Ok(m) => Ok(Some((std::fs::read(path)?, file_time(&m)))),
    }
}

/// A save on a card with the save history (ROCKNIX, the Brick, dArkOS): the save that is there goes into the game's
/// history first, and RomM's comes in as a version of it restored the history's way (`save_history::restore_battery`:
/// the current save kept as "Before restore", a journal against power cuts, the game's Continue state parked so it
/// can't bring the old save back).
pub struct HistoryPlace {
    pub history_root: PathBuf,
    pub save_root: PathBuf,
    pub states_dir: PathBuf,
    pub system: String,
    pub rom_stem: String,
    pub sram_path: PathBuf,
}

impl HistoryPlace {
    /// What would make the restore refuse, asked before the history is touched (a capture can make room by letting the
    /// oldest version go: never for a restore that then doesn't happen).
    fn refused(&self) -> Option<String> {
        use crate::save_history as h;
        if h::has_open_conflict(&self.sram_path) {
            return Some("two versions of this save wait for a choice (Settings › Connections › Syncthing)".into());
        }
        match h::pending_restore_paths(&self.history_root) {
            Ok(None) => None,
            Ok(Some(_)) => Some("an older save restore is waiting to finish".into()),
            Err(e) => Some(e),
        }
    }

    /// The history's limits with room for this sync's two versions (RomM's, and the save there before it): nothing of
    /// the history is let go for a restore that might still be refused; the next ordinary capture trims it as always.
    fn limits() -> crate::save_history::Limits {
        let d = crate::save_history::Limits::default();
        crate::save_history::Limits { max_per_game: d.max_per_game + 2, global_cap_bytes: u64::MAX, ..d }
    }

    fn capture(&self, bytes: &[u8]) -> Result<String, String> {
        use crate::save_history as h;
        // The cartridge clock here goes with RomM's version (RomM keeps none): restoring it from Older saves later
        // keeps the game's clock instead of resetting it.
        let rtc_path = self.sram_path.with_extension("rtc");
        let rtc = std::fs::read(&rtc_path).ok().filter(|b| !b.is_empty());
        // An "In-game save" (no reason of its own, so an older pocket-ui still reads the history after a downgrade).
        match h::capture(&self.history_root, &self.save_root, &self.sram_path, bytes, rtc.as_ref().map(|_| rtc_path.as_path()), rtc.as_deref(), h::Reason::BeforeOverwrite, h::now_secs(), Self::limits())
            .map_err(|e| e.to_string())?
        {
            h::CaptureOutcome::Saved(_) | h::CaptureOutcome::Duplicate | h::CaptureOutcome::Cooldown => {}
            h::CaptureOutcome::Skipped(why) => return Err(format!("save history: {why}")),
        }
        let want = h::combined_sha256(bytes, rtc.as_deref());
        let dir = h::game_dir(&self.history_root, &self.save_root, &self.sram_path);
        // The version must be there as these bytes (a damaged copy with the right name is no copy), and on the card for
        // good: its folders synced up to the history's root.
        let id = h::list_entries(&self.history_root, &self.save_root, &self.sram_path)
            .into_iter()
            .find(|e| e.sha256 == want && std::fs::read(dir.join(&e.stored)).is_ok_and(|b| b == bytes))
            .map(|e| e.id)
            .ok_or_else(|| "save history: RomM's version is not in the history".to_string())?;
        let mut d = dir.as_path();
        loop {
            sync_dir(d).map_err(|e| format!("save history: {e}"))?;
            if d == self.history_root.as_path() {
                break;
            }
            d = d.parent().filter(|p| p.starts_with(&self.history_root)).unwrap_or(self.history_root.as_path());
        }
        if let Some(p) = self.history_root.parent() {
            sync_dir(p).map_err(|e| format!("save history: {e}"))?;
        }
        Ok(id)
    }

    /// Syncthing holds still while a save is put in place (as for Older saves): nothing it brings lands between the
    /// copy of the save there and the rename.
    #[cfg(all(target_os = "linux", not(target_os = "emscripten")))]
    fn hold(&self) -> Result<crate::sync::RestoreHold, String> {
        crate::sync::hold_for_restore(&[self.save_root.as_path(), self.states_dir.as_path(), self.sram_path.as_path()], false)
    }

    #[cfg(not(all(target_os = "linux", not(target_os = "emscripten"))))]
    fn hold(&self) -> Result<(), String> {
        Ok(())
    }
}

impl Place for HistoryPlace {
    fn read(&self) -> std::io::Result<Option<(Vec<u8>, u64)>> {
        read_file(&self.sram_path)
    }

    fn install(&self, bytes: &[u8], at: u64, still: &dyn Fn() -> Result<(), String>) -> Result<(), String> {
        self.install_noted(bytes, at, still, &mut |_| Ok(())).map_err(PlaceError::words)
    }

    /// The moments that make way are in the history's own journal.
    fn install_noted(&self, bytes: &[u8], at: u64, still: &dyn Fn() -> Result<(), String>, note: Note) -> Result<(), PlaceError> {
        use crate::save_history as h;
        if let Some(why) = self.refused() {
            return Err(why.into());
        }
        let _hold = self.hold()?;
        // A game that plays, or an import that isn't done with it, ends it before the history takes a version for nothing.
        let base = self.states_dir.join(&self.system).join(&self.rom_stem);
        drop(hold_game(&base)?);
        still()?;
        // RomM's save becomes a version in the history, then that version is restored. The cartridge clock (`.rtc`)
        // is not part of a RomM save: it stays as it is here.
        let id = self.capture(bytes)?;
        // And once more under the history's lock, where a restore from Older saves can't come in between.
        let mut noted = false;
        let last_word = || {
            still()?;
            noted = true;
            note(Vec::new())
        };
        let restored = h::restore_battery_checked(&self.history_root, &self.save_root, &self.states_dir, &self.system, &self.rom_stem, &self.sram_path, None, &id, h::now_secs(), Self::limits(), last_word);
        if let Err(e) = restored {
            return Err(match e {
                h::RestoreError::Io(why) if why == CHANGED || why == crate::save_copy::SAVES_IN_USE => PlaceError::Changed,
                // The history's journal has it now and finishes it. Nothing Syncthing brings may land before.
                e @ h::RestoreError::PartialCommit(_) if noted => {
                    #[cfg(all(target_os = "linux", not(target_os = "emscripten")))]
                    _hold.finish(true);
                    PlaceError::Unsure(format!("{e:?}"))
                }
                e => PlaceError::Failed(format!("{e:?}")),
            });
        }
        // The restore took the game's lock for itself. What somebody wrote since has its own time.
        let _game = hold_game(&base);
        if _game.is_ok() && read_file(&self.sram_path).is_ok_and(|now| now.is_some_and(|(b, _)| b == bytes)) {
            set_file_time(&self.sram_path, at);
        }
        Ok(())
    }

    fn files(&self) -> Option<Files> {
        Some(Files { save: self.sram_path.clone(), base: self.states_dir.join(&self.system).join(&self.rom_stem), history: Some(self.history_root.clone()) })
    }

    fn keep(&self, bytes: &[u8]) -> Result<(), String> {
        if let Some(why) = self.refused() {
            return Err(why);
        }
        self.capture(bytes).map(|_| ())
    }

    fn name(&self) -> String {
        self.sram_path.file_name().and_then(|n| n.to_str()).unwrap_or("save.srm").to_string()
    }

    fn keeps_history(&self) -> bool {
        true
    }

    fn continue_time(&self) -> Option<u64> {
        crate::save_history::auto_state_time(&self.states_dir, &self.system, &self.rom_stem)
    }
}

/// A save in a folder without the save history (pocket-ui for Android's player): the save there is copied to
/// `backups/romm/<date>/` first (made durable, folders included), then RomM's goes in with one rename (as Pocket Sync
/// does there).
pub struct BackupPlace {
    pub sram_path: PathBuf,
    pub backups: PathBuf,
    /// The player's folder of this game's states (`<files>/states/<key>`), for its Continue state.
    pub states: Option<PathBuf>,
}

/// A file's bytes, never through a link.
fn read_plain(path: &Path) -> std::io::Result<Vec<u8>> {
    use std::{io::Read, os::unix::fs::OpenOptionsExt};
    let mut bytes = Vec::new();
    std::fs::File::options().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(path)?.take(MAX_SAVE + 1).read_to_end(&mut bytes)?;
    Ok(bytes)
}

/// Makes `dir` when it is missing. Err: it can't be made, or something else has its name, a link to a folder included.
fn plain_dir(dir: &Path) -> Result<(), String> {
    let look = || std::fs::symlink_metadata(dir);
    let there = match look() {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => match std::fs::create_dir(dir) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => Err(e),
            _ => look(),
        },
        other => other,
    };
    match there {
        Ok(m) if m.is_dir() => Ok(()),
        Ok(_) => Err(format!("{} is not a plain folder", dir.display())),
        Err(e) => Err(e.to_string()),
    }
}

/// Syncs a folder's entry list to the card (a new file in it survives a power cut).
fn sync_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::File::open(dir)?.sync_all()
}

impl BackupPlace {
    /// What the game's lock is made of.
    fn base(&self) -> PathBuf {
        self.sram_path.with_file_name(self.sram_path.file_stem().unwrap_or_default())
    }

    /// `bytes` kept in today's backup folder under the save's name (a number added when one is there), on the card
    /// for good before this returns.
    fn back_up(&self, bytes: &[u8]) -> Result<(), String> {
        let name = self.name();
        let (y, m, d) = crate::civil_date::civil((now_secs() / 86_400) as i64);
        let romm = self.backups.join("romm");
        let dir = romm.join(format!("{y:04}-{m:02}-{d:02}"));
        if let Some(up) = self.backups.parent() {
            crate::fsutil::create_dir_all_checked(up).map_err(|e| e.to_string())?;
        }
        // A link instead of a folder or file can lead to the very save that is about to be replaced: that is no copy. Each is
        // looked at before anything is made in it.
        for d in [&self.backups, &romm, &dir] {
            plain_dir(d)?;
        }
        let stem = name.rsplit_once('.').map_or(name.as_str(), |(s, _)| s);
        let ext = name.rsplit_once('.').map_or("srm", |(_, e)| e);
        // The same bytes kept today already under this save's name: no second copy, but its folders made durable all the
        // same.
        let mut n = 0;
        let keep = loop {
            let p = dir.join(if n == 0 { format!("{stem}.{ext}") } else { format!("{stem} ({n}).{ext}") });
            match std::fs::symlink_metadata(&p) {
                Ok(m) if m.is_file() && read_plain(&p).is_ok_and(|b| b == bytes) => break p,
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                    crate::fsutil::write_atomic_checked(&p, bytes).map_err(|e| e.to_string())?;
                    break p;
                }
                _ => n += 1,
            }
            if n > 10_000 {
                return Err("the backup folder can't be read".into());
            }
        };
        crate::fsutil::verify_on_card(&keep, bytes)
            .and_then(|()| read_plain(&keep).map(|_| ()))
            .map_err(|e| format!("the backup can't be read back: {e}"))?;
        let mut dirs = vec![dir.as_path(), romm.as_path(), self.backups.as_path()];
        dirs.extend(self.backups.parent());
        for d in dirs {
            sync_dir(d).map_err(|e| format!("the backup folder can't be synced: {e}"))?;
        }
        Ok(())
    }

    /// The starts of the names of this game's Continue states: one per core (`frozen_phone::namespace`), some a folder down
    /// (`.cores/<core>/`, DSperate and armGBA). Those of a patched edition have a name and a Continue of their own.
    fn bases(&self) -> std::io::Result<Vec<PathBuf>> {
        let (Some(states), Some(stem)) = (&self.states, self.sram_path.file_stem()) else { return Ok(Vec::new()) };
        let mut found = vec![states.join(stem)];
        match std::fs::read_dir(states.join(".cores")) {
            Ok(cores) => {
                for core in cores {
                    found.push(core?.path().join(stem));
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
        }
        Ok(found)
    }

    /// Where the Continues here go so that none is resumed over the save that comes: under Load, with their pictures
    /// (`frozen_phone::kept`).
    fn parks(&self) -> std::io::Result<Vec<(PathBuf, Park)>> {
        use crate::{fsutil::with_suffix, slots};
        let mut out: Vec<(PathBuf, Park)> = Vec::new();
        for base in self.bases()? {
            for from in slots::auto_candidates(&slots::auto_path(&base), false) {
                let root = slots::auto_root(&from);
                let free = |p: &Path| matches!(std::fs::symlink_metadata(p), Err(e) if e.kind() == std::io::ErrorKind::NotFound);
                let kept = (0..10_000)
                    .map(|n| with_suffix(&root, &format!(".kept{n}")))
                    .find(|k| free(k) && free(&slots::preview_path(k)) && out.iter().all(|(_, p)| p.to != *k))
                    .ok_or_else(|| std::io::Error::other("no free name for the Continue here"))?;
                let Some(moment) = Park::of(&from, &kept)? else { continue };
                out.push((base.clone(), moment));
                for suffix in [".png", ".battery-unsaved"] {
                    let beside = with_suffix(&root, suffix);
                    if out.iter().all(|(_, p)| p.from != beside) {
                        out.extend(Park::of(&beside, &with_suffix(&kept, suffix))?.map(|p| (base.clone(), p)));
                    }
                }
            }
        }
        Ok(out)
    }

    fn park(parks: &[(PathBuf, Park)], game: &crate::save_copy::GameLock) -> Result<(), String> {
        use crate::moments::outside;
        for (base, p) in parks {
            if crate::slots::auto_candidates(&crate::slots::auto_path(base), false).contains(&p.from) {
                outside::park_at(base, &p.from, &p.to, &outside::Exclusion::of(game)).map_err(|e| e.to_string())?;
            } else {
                crate::fsutil::rename_no_replace(&p.from, &p.to).map_err(|e| e.to_string())?;
            }
        }
        for (base, _) in parks {
            if let Some(d) = base.parent() {
                crate::fsutil::sync_dir_checked(d).map_err(|e| e.to_string())?;
            }
        }
        Ok(())
    }
}

impl Place for BackupPlace {
    fn read(&self) -> std::io::Result<Option<(Vec<u8>, u64)>> {
        read_file(&self.sram_path)
    }

    fn install(&self, bytes: &[u8], at: u64, still: &dyn Fn() -> Result<(), String>) -> Result<(), String> {
        self.install_noted(bytes, at, still, &mut |_| Ok(())).map_err(PlaceError::words)
    }

    fn install_noted(&self, bytes: &[u8], at: u64, still: &dyn Fn() -> Result<(), String>, note: Note) -> Result<(), PlaceError> {
        // From the last look at the save to its time: an import exchanges the whole folder, and what is copied away here
        // has to be what is replaced.
        let game = hold_game(&self.base())?;
        still()?;
        if let Some((old, _)) = read_file(&self.sram_path)? {
            self.back_up(&old)?;
        }
        let folder = self.sram_path.parent().unwrap_or(Path::new("."));
        std::fs::create_dir_all(folder)?;
        let parks = self.parks()?;
        let moments: Vec<Park> = parks.iter().map(|(_, p)| p.clone()).collect();
        note(moments.clone())?;
        if let Err(why) = Self::park(&parks, &game) {
            return Err(op::unpark(&moments).map_or_else(PlaceError::Unsure, |()| why.into()));
        }
        // A card says only once that it couldn't write a folder: the write itself has to ask, right after its rename.
        if let Err(e) = still().map_err(PlaceError::from).and_then(|()| Ok(crate::fsutil::write_atomic_checked(&self.sram_path, bytes)?)) {
            // Its name may be the new save's already: then only the card's word is missing.
            if read_file(&self.sram_path).map_or(true, |now| now.is_some_and(|(b, _)| b == bytes)) {
                return Err(PlaceError::Unsure(e.words()));
            }
            return Err(op::unpark(&moments).map_or_else(PlaceError::Unsure, |()| e));
        }
        set_file_time(&self.sram_path, at);
        crate::fsutil::verify_on_card(&self.sram_path, bytes).map_err(|e| PlaceError::Unsure(format!("the card didn't confirm the save: {e}")))
    }

    fn files(&self) -> Option<Files> {
        Some(Files { save: self.sram_path.clone(), base: self.base(), history: None })
    }

    fn keep(&self, bytes: &[u8]) -> Result<(), String> {
        self.back_up(bytes)
    }

    fn name(&self) -> String {
        self.sram_path.file_name().and_then(|n| n.to_str()).unwrap_or("save.srm").to_string()
    }

    fn keeps_history(&self) -> bool {
        false
    }

    fn continue_time(&self) -> Option<u64> {
        // The states Continue loads, also taken by a start; not retired `.retry` ones.
        self.bases()
            .ok()?
            .iter()
            .flat_map(|b| crate::slots::auto_candidates(&crate::slots::auto_path(b), false))
            .filter_map(|p| std::fs::symlink_metadata(p).ok().filter(|m| m.is_file()).map(|m| file_time(&m)))
            .max()
    }
}

#[cfg(test)]
#[path = "romm_saves_tests.rs"]
mod tests;

#[cfg(test)]
#[test]
fn romm_backup_failure_and_cancellation_before_rename_leave_the_original_intact() {
    use std::fs;
    let d = tempfile::tempdir().unwrap();
    let place = BackupPlace { sram_path: d.path().join("Game.srm"), backups: d.path().join("backups"), states: None };
    let old = b"previous progress";
    fs::write(&place.sram_path, old).unwrap();
    fs::write(&place.backups, b"blocked").unwrap();
    assert!(place.install(b"next", 0, &|| Ok(())).is_err());
    assert_eq!(fs::read(&place.sram_path).unwrap(), old);
    fs::remove_file(&place.backups).unwrap();
    let check = || {
        if place.backups.exists() { Err(CHANGED.into()) } else { Ok(()) }
    };
    assert_eq!(place.install(b"next", 0, &check), Err(CHANGED.into()));
    let day = fs::read_dir(place.backups.join("romm")).unwrap().next().unwrap().unwrap().path();
    assert_eq!(fs::read(day.join("Game.srm")).unwrap(), old);
    assert_eq!(fs::read(&place.sram_path).unwrap(), old);
    assert_eq!(fs::read_dir(d.path()).unwrap().count(), 2);
    place.install(b"next", 0, &|| Ok(())).unwrap();
    assert_eq!(fs::read(&place.sram_path).unwrap(), b"next");
}
