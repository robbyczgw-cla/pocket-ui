//! RomM save sync (docs/ROMM.md "Saves", docs/user/romm.md): the in-game save of a game that came from RomM goes to
//! RomM after it was played and comes back on every Pocket paired with the same RomM, so a game goes on where it was
//! left on another handheld.
//!
//! * **Where on RomM.** Every save goes into the game's slot `autosave` (`POST /api/saves?rom_id&slot=autosave`), as
//!   RomM's own player in the browser, grout and Argosy do, so their saves come here too. RomM keeps every upload of a
//!   slot as a version of its own; the newest is the save. It names each by the MD5 of its bytes (`content_hash`).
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
//! * **Offline.** The game plays with its own save; a save that couldn't go up waits ([`Base::waiting`]) and goes with
//!   the next sync of that game (after the next game, at start, from the RomM page).
//! * **Never while a game runs.** [`Gate`]: closed while a game runs or is about to start, so a sync still under way
//!   (after the last game, a retry, a start that stopped waiting) writes no save then. A job made before the switch went
//!   off or the Pocket was unpaired does nothing ([`Ctx::wanted`]). A save RomM names no MD5 for is left alone.
//!
//! Every function here talks to the server or touches files: a worker's job. [`sync_game`] runs one game's sync at a
//! time in the whole program.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::romm::{Failure, Fetched, Net};

/// RomM's slot for the save that is played on: the one every client syncs.
pub const SLOT: &str = "autosave";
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
}

impl Book {
    pub fn path(data_dir: &Path) -> PathBuf {
        crate::romm::dir(data_dir).join(BOOK_FILE)
    }

    /// The book; an unreadable one is an empty one (it decides nothing: every save is then "played apart" once and
    /// both are kept).
    pub fn load(data_dir: &Path) -> Book {
        std::fs::read(Self::path(data_dir)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    pub fn save(&self, data_dir: &Path) -> std::io::Result<()> {
        std::fs::create_dir_all(crate::romm::dir(data_dir))?;
        let json = serde_json::to_vec(self).map_err(std::io::Error::other)?;
        crate::fsutil::write_atomic(&Self::path(data_dir), &json)
    }

    /// Saves that wait to go up.
    pub fn waiting(&self) -> Vec<u64> {
        self.games.iter().filter(|(_, b)| b.waiting).map(|(id, _)| *id).collect()
    }

    /// Games to sync again when RomM answers: saves that wait, and uploads whose play time label is still owed.
    pub fn to_retry(&self) -> Vec<u64> {
        self.games.iter().filter(|(_, b)| b.waiting || b.label_due.is_some()).map(|(id, _)| *id).collect()
    }

    /// Whether RomM has another save kept aside under this Pocket's newer Continue state ([`Outcome::KeptAside`]).
    pub fn has_aside(&self, rom_id: u64) -> bool {
        self.games.get(&rom_id).is_some_and(|b| b.aside.is_some())
    }

    /// Whether RomM holds this game's current battery save (`save_word`, or [`crate::romm_states::NO_SAVE`] when the
    /// game has none): agreed, nothing waiting to go up, and no RomM save kept aside under a newer Continue state.
    pub fn save_on_romm(&self, rom_id: u64, save_word: &str) -> bool {
        let entry = self.games.get(&rom_id);
        if entry.is_some_and(|b| b.aside.is_some()) {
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
/// sync after it (powered off from the game, Cartridge mode's Quit). A file of its own, no lock: the start never waits.
pub fn mark_played(data_dir: &Path, rom_id: u64) {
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
    let mut book = Book::load(data_dir);
    f(&mut book);
    let _ = book.save(data_dir);
    book
}

/// Unpaired: the book goes with the account (another server's versions mean nothing).
pub fn forget(data_dir: &Path) {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let _ = std::fs::remove_file(Book::path(data_dir));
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
    origin_device_id: Option<String>,
    #[serde(default)]
    missing_from_fs: Option<bool>,
    #[serde(default)]
    labels: Option<Vec<Option<String>>>,
}

/// "2026-12-03T23:14:29.080817+00:00", "…Z", "…" (UTC) → seconds since 1970.
pub fn parse_time(s: &str) -> Option<u64> {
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
    let ss = match t.next() {
        None => 0,
        Some(x) if !x.is_empty() && x.bytes().all(|b| b.is_ascii_digit() || b == b'.') => x.parse::<f64>().ok().filter(|v| v.is_finite())? as i64,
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
    u64::try_from(days * 86_400 + hh * 3600 + mm * 60 + ss - offset).ok()
}

fn api(server: &str, path: &str) -> String {
    format!("{server}{path}")
}

/// RomM's newest save of game `rom_id` in [`SLOT`] (`GET /api/saves?rom_id&slot`), None when it has none.
pub fn newest(net: &dyn Net, server: &str, token: &str, rom_id: u64) -> Result<Option<ServerSave>, Failure> {
    newest_in_slot(net, server, token, rom_id).map(|(s, _)| s)
}

/// RomM's newest valid save in [`SLOT`] and whether a skipped ghost row (0-byte or `missing_from_fs`) sits on top of it
/// in the same slot (which causes RomM to reject `overwrite=false` with HTTP 409).
fn newest_in_slot(net: &dyn Net, server: &str, token: &str, rom_id: u64) -> Result<(Option<ServerSave>, bool), Failure> {
    let a = net.call("GET", &api(server, &format!("/api/saves?rom_id={rom_id}&slot={SLOT}")), Some(token), None);
    if let Some(f) = Failure::of_status(a.status) {
        return Err(f);
    }
    // Row by row: one odd old row (a field null) never hides the good ones.
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&a.body).map_err(|_| Failure::NotRomm)?;
    let list: Vec<SaveJson> = rows.into_iter().filter_map(|r| serde_json::from_value(r).ok()).collect();
    // A server older than slots answers every save of the game: only the slot's count.
    let mut valid: Option<ServerSave> = None;
    let mut skipped: Vec<(u64, u64)> = Vec::new();
    for s in list.into_iter().filter(|s| s.slot.as_deref() == Some(SLOT)) {
        let updated = s.updated_at.as_deref().and_then(parse_time).unwrap_or(0);
        // An empty or missing-from-disk save is no save (nothing could come of it); one whose size RomM doesn't say still counts.
        if s.missing_from_fs == Some(true) || s.file_size_bytes == Some(0) {
            skipped.push((updated, s.id));
            continue;
        }
        let cand = ServerSave {
            id: s.id,
            md5: s.content_hash.filter(|h| h.len() == 32 && h.bytes().all(|b| b.is_ascii_hexdigit())).map(|h| h.to_ascii_lowercase()),
            size: s.file_size_bytes.unwrap_or(0),
            updated,
            device: s.origin_device_id.filter(|d| !d.is_empty()),
            played: s.labels.iter().flatten().flatten().find_map(|l| l.strip_prefix(PLAYED)).and_then(parse_time),
        };
        if valid.as_ref().is_none_or(|cur| (cand.updated, cand.id) > (cur.updated, cur.id)) {
            valid = Some(cand);
        }
    }
    let skipped_on_top = skipped.iter().any(|&(u, id)| valid.as_ref().is_none_or(|v| (u, id) > (v.updated, v.id) || id > v.id));
    Ok((valid, skipped_on_top))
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
    let name = name.trim();
    let short = name.strip_prefix("pocket-ui (").and_then(|n| n.strip_suffix(')')).unwrap_or(name);
    (!short.is_empty() && short.chars().count() <= 48).then(|| short.to_string())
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
    let ours_changed = local != base.md5;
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

/// Where a game's save is on this Pocket, and how a save is put there.
pub trait Place {
    /// The save now and its file time (seconds since 1970); None when the game has none yet. A file larger than
    /// [`MAX_SAVE`] is an error, never read into memory.
    fn read(&self) -> std::io::Result<Option<(Vec<u8>, u64)>>;
    /// Puts `bytes` in the save's place, keeping the save there now first (in the game's save history, or a backup).
    /// `still` is asked right before anything is written (after Syncthing holds still): Err from it stops the install.
    /// Err: nothing was changed.
    fn install(&self, bytes: &[u8], still: &dyn Fn() -> Result<(), String>) -> Result<(), String>;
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
    /// Gives the save the time it was played (a save that came from RomM). A time from a clock never set is left alone.
    fn set_time(&self, _t: u64) {}
}

/// Whether saves may be written now: closed while a game runs or is about to start (the start that stopped waiting for
/// its sync closes it at once), open again when it ended. A save that would come down while it is closed comes at the
/// next sync. One for the whole program (the App's); tests make their own.
///
/// A sync takes a ticket when it starts ([`Gate::ticket`]); it may write only while the gate is open *and* no game
/// started since: a sync that began before a game never writes after it, even once that game ended (its view of the
/// save is old by then).
pub struct Gate(Mutex<(bool, u64)>);

impl Default for Gate {
    fn default() -> Self {
        Gate(Mutex::new((true, 0)))
    }
}

impl Gate {
    fn state(&self) -> std::sync::MutexGuard<'_, (bool, u64)> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// No write after this, and none of any sync that began before; waits for one under way.
    pub fn close(&self) {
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
/// RomM took the bytes but keeps another version on top.
const NOT_ON_TOP: &str = "RomM keeps another version of this save on top";

/// No save yet: an empty file, or one all of one byte (a cartridge's blank memory a core wrote at a first start).
pub(crate) fn is_blank(b: &[u8]) -> bool {
    b.is_empty() || (b.iter().all(|x| *x == b[0]) && (b[0] == 0 || b[0] == 0xff))
}

/// One sync at a time in the whole program: the after-game sync of one game and the start of the next never cross.
static ONE: Mutex<()> = Mutex::new(());

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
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
fn download(ctx: &Ctx, s: &ServerSave) -> Result<Vec<u8>, Outcome> {
    let Some(md5) = &s.md5 else { return Err(Outcome::Failed("RomM gives no checksum for this save".into())) };
    if s.size > MAX_SAVE {
        return Err(Outcome::Failed(format!("RomM's save is {} bytes, not a battery save", s.size)));
    }
    let dir = work_dir(ctx.data_dir);
    std::fs::create_dir_all(&dir).map_err(|e| Outcome::Failed(e.to_string()))?;
    let part = dir.join(format!("down-{}", s.id));
    let _ = std::fs::remove_file(&part);
    let mut url = api(ctx.server, &format!("/api/saves/{}/content", s.id));
    if let Some(d) = ctx.device_id {
        url.push_str(&format!("?device_id={}", crate::romm::encode_segment(d)));
    }
    let stop = AtomicBool::new(false);
    let got = ctx.net.fetch(&url, ctx.token, &part, if s.size > 0 { s.size } else { MAX_SAVE }, &stop, &|_| {});
    // Never more than the save RomM described (or a battery save's most) is read back.
    let bytes = match std::fs::metadata(&part) {
        Ok(m) if (s.size > 0 && m.len() == s.size) || (s.size == 0 && m.len() > 0 && m.len() <= MAX_SAVE) => std::fs::read(&part),
        Ok(_) => Ok(Vec::new()),
        Err(e) => Err(e),
    };
    let _ = std::fs::remove_file(&part);
    match got {
        Fetched::Done => {}
        Fetched::Status(404) if device_deleted(ctx) => return Err(Outcome::Waiting(Failure::SignedOut)),
        Fetched::Status(code) => return Err(Outcome::Waiting(Failure::of_status(code).unwrap_or(Failure::Server(code)))),
        Fetched::Unreachable => return Err(Outcome::Waiting(Failure::Unreachable)),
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

/// What an upload found.
enum Sent {
    /// RomM keeps it: its id there.
    Kept(u64),
    /// RomM has a version this Pocket hasn't seen (409).
    Behind,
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

/// `ready`: asked right before the POST (no game started meanwhile). Always sends `overwrite=false` so RomM's server-side
/// conflict check can never be bypassed across a concurrent upload.
fn upload(ctx: &Ctx, rom_id: u64, name: &str, bytes: &[u8], md5: &str, ready: &dyn Fn() -> bool) -> Sent {
    let dir = work_dir(ctx.data_dir);
    if std::fs::create_dir_all(&dir).is_err() {
        return Sent::Failed(Failure::CantWrite);
    }
    // The bytes that were hashed go, not the file again (it can't change meanwhile, but this says so).
    let file = dir.join(format!("up-{rom_id}"));
    if crate::fsutil::write_atomic(&file, bytes).is_err() {
        return Sent::Failed(Failure::CantWrite);
    }
    let mut url = api(
        ctx.server,
        &format!("/api/saves?rom_id={rom_id}&slot={SLOT}&emulator={}&content_hash={md5}&overwrite=false", crate::romm::encode_segment(ctx.emulator)),
    );
    if let Some(d) = ctx.device_id {
        url.push_str(&format!("&device_id={}", crate::romm::encode_segment(d)));
    }
    if !ready() {
        let _ = std::fs::remove_file(&file);
        return Sent::Late;
    }
    let a = ctx.net.upload(&url, ctx.token, "saveFile", name, &file);
    let _ = std::fs::remove_file(&file);
    match a.status {
        409 => Sent::Behind,
        404 if ctx.device_id.is_some_and(|d| is_device_not_found(&a.body, d) || device_deleted(ctx)) => Sent::Failed(Failure::SignedOut),
        200..=299 => match serde_json::from_slice::<IdJson>(&a.body) {
            Ok(j) => Sent::Kept(j.id),
            Err(_) => Sent::Failed(Failure::NotRomm),
        },
        s => Sent::Failed(Failure::of_status(s).unwrap_or(Failure::Server(s))),
    }
}

/// One game's sync, under the one-sync lock. Everything it changes in the book goes through here.
struct Run<'a> {
    ctx: &'a Ctx<'a>,
    rom_id: u64,
    place: &'a dyn Place,
    book: Book,
    local: Option<(Vec<u8>, u64, String, u64)>,
    /// The gate's ticket from the sync's start ([`Gate::ticket`]).
    ticket: u64,

}

impl Run<'_> {
    /// The book on the card, unless the sync is no longer wanted (unpaired: its book is gone and stays gone).
    fn save_book(&mut self) {
        if (self.ctx.wanted)() {
            let _ = self.book.save(self.ctx.data_dir);
        }
    }

    /// Both sides agree on this version now.
    fn agreed(&mut self, md5: String, id: u64) {
        // A label owed for these very bytes goes on this version now (never on another's).
        let owed = self.book.games.get(&self.rom_id).and_then(|b| b.label_due.clone());
        let label_due = match owed {
            Some((m, t)) if m == md5 => (!self.send_label(id, t)).then_some((m, t)),
            // Owed for other bytes: that upload never landed, or another save came after it. Nothing to label.
            _ => None,
        };
        self.book.games.insert(self.rom_id, Base { md5, id, waiting: false, aside: None, installing: None, label_due });
        self.book.synced_at = now_secs();
        self.save_book();
    }

    /// Nothing changed on either side: the agreement stands as it was (its time too: play kept in a Continue state since
    /// still counts as not on RomM), and a play time label that didn't go yet goes now.
    fn unchanged_both(&mut self, id: u64) {
        // The same as agreed on both sides: nothing waits and nothing is kept aside.
        if let Some(b) = self.book.games.get_mut(&self.rom_id).filter(|b| b.waiting || b.aside.is_some()) {
            b.waiting = false;
            b.aside = None;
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
        let url = api(self.ctx.server, &format!("/api/saves?rom_id={}&slot={SLOT}", self.rom_id));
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
        let put = self.ctx.net.call("PUT", &api(self.ctx.server, &format!("/api/saves/{id}/labels")), Some(self.ctx.token), Some(&body));
        (200..300).contains(&put.status) || put.status == 404 || put.status == 405
    }

    /// RomM couldn't be asked or a step broke off: a save that changed here waits for the next sync (one that didn't
    /// change has nothing to wait for).
    fn wait(&mut self, o: Outcome) -> Outcome {
        if let Some((_, _, m, _)) = &self.local {
            let base = self.book.games.entry(self.rom_id).or_default();
            base.waiting = *m != base.md5;
            self.save_book();
        }
        o
    }

    fn from(&self, s: &ServerSave) -> Option<String> {
        s.device.as_deref().and_then(|d| device_name(self.ctx.net, self.ctx.server, self.ctx.token, d, self.ctx.device_id))
    }

    /// Writes on this Pocket go through here: only while no game started since the sync began, and the sync is still
    /// wanted (the switch, the pairing: asked again, a download can take long).
    fn write<T>(&self, f: impl FnOnce() -> T) -> Result<T, Outcome> {
        if !(self.ctx.wanted)() {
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
        // This Pocket's Continue state is newer play than both its battery save and RomM's: putting RomM's save in would
        // set that moment aside where Continue doesn't see it. RomM's is kept here instead, said once.
        let battery = self.local.as_ref().map(|(_, _, _, t)| *t);
        if let Some(c) = self.place.continue_time().filter(|c| battery.is_none_or(|b| *c > b) && ours_newer(*c, s.time())) {
            let _ = c;
            if self.book.games.get(&self.rom_id).and_then(|b| b.aside.as_ref()) == s.md5.as_ref() {
                // Kept aside already: nothing of the older battery save here is to go up either.
                if let Some(b) = self.book.games.get_mut(&self.rom_id).filter(|b| b.waiting) {
                    b.waiting = false;
                    self.save_book();
                }
                return Err(Outcome::Same);
            }
            let theirs = download(self.ctx, s)?;
            let place = self.place;
            self.write(|| place.keep(&theirs))?.map_err(Outcome::Failed)?;
            let base = self.book.games.entry(self.rom_id).or_default();
            base.aside = s.md5.clone();
            // The battery save here is older than RomM's: nothing of it is to go up (the next in-game save will).
            base.waiting = false;
            self.save_book();
            return Err(Outcome::KeptAside);
        }
        let bytes = download(self.ctx, s)?;
        let md5 = crate::md5::hex(&bytes);
        // Noted before the write, cleared when both sides agree (right after it): see `Base::installing`.
        self.book.games.entry(self.rom_id).or_default().installing = Some((md5.clone(), apart));
        self.save_book();
        let place = self.place;
        let still = || self.unchanged();
        match self.write(|| place.install(&bytes, &still))? {
            // The save carries when it was played, not when it came: a file time is how this Pocket later tells which
            // of two saves is newer.
            Ok(()) => place.set_time(s.time()),
            Err(why) if why == CHANGED => return Err(Outcome::Late),
            Err(why) => return Err(Outcome::Failed(why)),
        }
        self.agreed(md5, s.id);
        Ok(())
    }

    /// Right before a write: still wanted (the switch can go off while Syncthing is asked to hold still), and the save
    /// is still the one this sync decided on (a restore from Older saves, or Syncthing, may have changed it meanwhile:
    /// then nothing is written, the next sync decides anew).
    fn unchanged(&self) -> Result<(), String> {
        if !(self.ctx.wanted)() {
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
        let theirs = download(self.ctx, s)?;
        let place = self.place;
        match self.write(|| place.keep(&theirs))? {
            Ok(()) => Ok(()),
            Err(why) => Err(Outcome::Failed(why)),
        }
    }

    /// Ours up; RomM's newest is checked to be ours after (a RomM that takes the bytes but leaves another version on
    /// top, as 5.0 does for bytes it had already, would otherwise give that one back next time as "changed there").
    fn send(&mut self) -> Sent {
        if !(self.ctx.wanted)() {
            return Sent::Failed(Failure::Stopped);
        }
        // Nothing goes up once a game started since this sync began (it may be saving a newer one right now).
        if self.ctx.gate.ticket() != Some(self.ticket) {
            return Sent::Late;
        }
        // The battery save's own time goes on RomM, never a Continue state's (that play is not in these bytes).
        let Some((bytes, _, md5, time)) = &self.local else { return Sent::Failed(Failure::Gone) };
        let time = *time;
        let (bytes, md5) = (bytes.clone(), md5.clone());
        // The label is owed from before the upload: RomM may take the bytes and the answer still get lost.
        if time >= CLOCK_SET {
            self.book.games.entry(self.rom_id).or_default().label_due = Some((md5.clone(), time));
            self.save_book();
        }
        let (gate, ticket, wanted) = (self.ctx.gate, self.ticket, self.ctx.wanted);
        match upload(self.ctx, self.rom_id, &self.place.name(), &bytes, &md5, &|| wanted() && gate.ticket() == Some(ticket)) {
            Sent::Kept(id) => match newest(self.ctx.net, self.ctx.server, self.ctx.token, self.rom_id) {
                Ok(Some(n)) if n.md5.as_deref() == Some(md5.as_str()) => Sent::Kept(n.id.max(id)),
                Ok(_) => Sent::NotOnTop,
                Err(f) => Sent::Failed(f),
            },
            other => other,
        }
    }

    /// RomM keeps another version on top: said once as a save that didn't sync, and no longer counted as waiting.
    fn not_on_top(&mut self) -> Outcome {
        if let Some(b) = self.book.games.get_mut(&self.rom_id) {
            b.waiting = false;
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
        // A first meeting (this Pocket never agreed with RomM on this game): RomM's save is the one the other Pockets
        // play on, it comes, and the save here is kept (a save made before pairing, or a core's empty memory card from
        // a first start, never goes over it by its newer file time).
        let first = self.book.games.get(&self.rom_id).is_none_or(|b| b.md5.is_empty());
        if first || !ours_newer(time, s.time()) {
            let from = self.from(s);
            return match self.fetch(s) {
                Ok(()) => Outcome::KeptTheirs { from },
                Err(Outcome::Waiting(f)) => self.wait(Outcome::NotFetched(f)),
                Err(o) => o,
            };
        }
        // Ours wins. RomM keeps every upload of the slot, but a server can be set to keep fewer: RomM's save is kept
        // here too before ours goes over it.
        let theirs = match download(self.ctx, s) {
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
        // Without `overwrite`: the download just now told RomM this Pocket has its version, so only a save that came
        // meanwhile (or a skipped 0-byte / missing-from-disk ghost entry on top of it) makes it refuse (409).
        self.send_after_seen(md5, Outcome::KeptOurs)
    }
}

/// One game's sync: RomM's newest save and the one here compared with the last agreed version, then the step
/// ([`decide`]). Blocks: a worker's job.
pub fn sync_game(ctx: &Ctx, rom_id: u64, place: &dyn Place) -> Outcome {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    if !(ctx.wanted)() {
        return Outcome::Same;
    }
    // A game runs (or is starting): nothing now; the save comes or goes with the next sync.
    let Some(ticket) = ctx.gate.ticket() else { return Outcome::Late };
    let local = match place.read() {
        // An empty file, or one all of one byte (a cartridge's blank memory a core wrote at the first start), is no save.
        Ok(Some((b, _))) if is_blank(&b) => None,
        Ok(Some((b, t))) => {
            let m = crate::md5::hex(&b);
            Some((b, t, m, t))
        }
        Ok(None) => None,
        Err(e) => return Outcome::Failed(e.to_string()),
    };
    let book = Book::load(ctx.data_dir);
    let base = book.games.get(&rom_id).cloned().filter(|b| !b.md5.is_empty());
    let mut run = Run { ctx, rom_id, place, book, local, ticket };
    let server = match newest(ctx.net, ctx.server, ctx.token, rom_id) {
        Ok(s) => s,
        Err(f) => return run.wait(Outcome::Waiting(f)),
    };
    // A save without RomM's MD5 can't be compared or checked whole: left alone, nothing written either way.
    if server.as_ref().is_some_and(|s| s.md5.is_none()) {
        return run.settle(Outcome::Failed("RomM gives no checksum for this save".into()));
    }
    let local_md5 = run.local.as_ref().map(|(_, _, m, _)| m.clone());
    let o = match (decide(local_md5.as_deref(), base.as_ref(), server.as_ref()), server) {
        (Step::Nothing, Some(s)) => {
            // RomM's version was being put in place when the last sync stopped (a power cut): it is here now, and said.
            let noted = run.book.games.get(&rom_id).and_then(|b| b.installing.clone());
            if let (Some((m, apart)), Some(l)) = (noted, &local_md5) {
                if *l == m {
                    run.agreed(m, s.id);
                    return if apart { Outcome::KeptTheirs { from: None } } else { Outcome::Fetched { from: None } };
                }
            }
            match (local_md5, &base) {
                // The same on both sides, but not what the book says they agreed on (an upload whose answer broke
                // off): agreed now, so an old agreement never decides later.
                (Some(m), Some(b)) if b.md5 != m => run.agreed(m, s.id),
                // The same as agreed: it stays as it was.
                (_, Some(_)) => run.unchanged_both(s.id),
                // The same bytes on both sides, never agreed before: agreed now.
                (Some(m), None) => run.agreed(m, s.id),
                (None, None) => {}
            }
            Outcome::Same
        }
        // Nothing anywhere (a first save that waited, removed since): nothing waits or is kept aside any more.
        (Step::Nothing, None) => {
            if let Some(b) = run.book.games.get_mut(&rom_id).filter(|b| b.waiting || b.label_due.is_some() || b.aside.is_some()) {
                b.waiting = false;
                b.label_due = None;
                b.aside = None;
                run.save_book();
            }
            Outcome::Same
        }
        (Step::Fetch, Some(s)) => {
            let from = run.from(&s);
            match run.fetch(&s) {
                Ok(()) => Outcome::Fetched { from },
                Err(Outcome::Waiting(f)) => run.wait(Outcome::NotFetched(f)),
                Err(o) => o,
            }
        }
        (Step::Send, s) => match s.as_ref().filter(|s| base.as_ref().is_some_and(|b| s.md5.as_deref() == Some(b.md5.as_str()))).map(|s| run.keep_theirs(s)) {
            Some(Err(o @ Outcome::Waiting(_))) => run.wait(o),
            Some(Err(o)) => o,
            _ => match run.send() {
            Sent::Kept(id) => {
                run.agreed(local_md5.unwrap_or_default(), id);
                Outcome::Sent
            }
            // RomM has a version this Pocket hasn't registered there. Its newest is the one we agreed on (RomM only
            // doesn't know we have it): fetch it to register this device and retry without `overwrite=true`.
            // Someone else saved meanwhile: played apart after all. If only a 0-byte or `missing_from_fs` ghost row
            // blocks the slot, never send `overwrite=true`: treat 409 as a conflict and keep the local save waiting.
            Sent::Behind => match newest_in_slot(ctx.net, ctx.server, ctx.token, rom_id) {
                // Someone sent the very same bytes meanwhile: nothing to do.
                Ok((Some(s), _)) if s.md5.is_some() && s.md5 == local_md5 => {
                    run.agreed(local_md5.clone().unwrap_or_default(), s.id);
                    Outcome::Same
                }
                Ok((Some(s), _)) if base.as_ref().is_some_and(|b| s.md5.as_deref() == Some(b.md5.as_str())) => run.resend(&s),
                Ok((None, skipped_on_top)) => {
                    if skipped_on_top {
                        println!(
                            "romm: save upload for game {rom_id} skipped after HTTP 409 (unusable empty or missing_from_fs entry on top of slot; refusing overwrite=true)"
                        );
                    } else {
                        println!("romm: save upload for game {rom_id} skipped after HTTP 409 conflict; waiting for next sync");
                    }
                    run.wait(Outcome::Waiting(Failure::Server(409)))
                }
                Ok((Some(s), _)) if s.md5.is_some() => run.apart(&s),
                Ok((Some(_), _)) => Outcome::Failed("RomM gives no checksum for this save".into()),
                Err(f) => run.wait(Outcome::Waiting(f)),
            },
            Sent::Late => Outcome::Late,
            Sent::NotOnTop => run.not_on_top(),
            Sent::Failed(f) => run.wait(Outcome::Waiting(f)),
            },
        },
        (Step::Apart, Some(s)) => run.apart(&s),
        // `decide` gives no other pairs.
        _ => Outcome::Same,
    };
    run.settle(o)
}

impl Run<'_> {
    /// Uploads with `overwrite=false` after `download(s)` already told RomM this Pocket has `s`.
    /// Never retries with `overwrite=true`: if a concurrent save or a skipped 0-byte / `missing_from_fs` ghost row
    /// still produces HTTP 409, the upload is skipped as a conflict rather than risking another device's save.
    fn send_after_seen(&mut self, md5: String, ok: Outcome) -> Outcome {
        match self.send() {
            Sent::Kept(id) => {
                self.agreed(md5, id);
                ok
            }
            Sent::Behind => {
                if matches!(newest_in_slot(self.ctx.net, self.ctx.server, self.ctx.token, self.rom_id), Ok((_, true))) {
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
        match download(self.ctx, s) {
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

    fn install(&self, bytes: &[u8], still: &dyn Fn() -> Result<(), String>) -> Result<(), String> {
        use crate::save_history as h;
        if let Some(why) = self.refused() {
            return Err(why);
        }
        let _hold = self.hold()?;
        still()?;
        // RomM's save becomes a version in the history, then that version is restored. The cartridge clock (`.rtc`)
        // is not part of a RomM save: it stays as it is here.
        let id = self.capture(bytes)?;
        // And once more under the history's lock, where a restore from Older saves can't come in between.
        h::restore_battery_checked(&self.history_root, &self.save_root, &self.states_dir, &self.system, &self.rom_stem, &self.sram_path, None, &id, h::now_secs(), Self::limits(), still)
            .map(|_| ())
            .map_err(|e| match e {
                h::RestoreError::Io(why) if why == CHANGED => why,
                e => format!("{e:?}"),
            })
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

    fn set_time(&self, t: u64) {
        set_file_time(&self.sram_path, t);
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

/// Syncs a folder's entry list to the card (a new file in it survives a power cut).
fn sync_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::File::open(dir)?.sync_all()
}

impl BackupPlace {
    /// `bytes` kept in today's backup folder under the save's name (a number added when one is there), on the card
    /// for good before this returns.
    fn back_up(&self, bytes: &[u8]) -> Result<(), String> {
        let name = self.name();
        let (y, m, d) = crate::civil_date::civil((now_secs() / 86_400) as i64);
        let romm = self.backups.join("romm");
        let dir = romm.join(format!("{y:04}-{m:02}-{d:02}"));
        std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
        let stem = name.rsplit_once('.').map_or(name.as_str(), |(s, _)| s);
        let ext = name.rsplit_once('.').map_or("srm", |(_, e)| e);
        // The same bytes kept today already: no second copy, but its folders made durable all the same.
        let have = std::fs::read_dir(&dir).into_iter().flatten().flatten().any(|e| std::fs::read(e.path()).is_ok_and(|b| b == bytes));
        let mut n = 0;
        let keep = loop {
            let p = dir.join(if n == 0 { format!("{stem}.{ext}") } else { format!("{stem} ({n}).{ext}") });
            if !p.exists() {
                break p;
            }
            n += 1;
        };
        if !have {
            crate::fsutil::write_atomic(&keep, bytes).map_err(|e| e.to_string())?;
        }
        let mut dirs = vec![dir.as_path(), romm.as_path(), self.backups.as_path()];
        dirs.extend(self.backups.parent());
        for d in dirs {
            sync_dir(d).map_err(|e| format!("the backup folder can't be synced: {e}"))?;
        }
        Ok(())
    }
}

impl Place for BackupPlace {
    fn read(&self) -> std::io::Result<Option<(Vec<u8>, u64)>> {
        read_file(&self.sram_path)
    }

    fn install(&self, bytes: &[u8], still: &dyn Fn() -> Result<(), String>) -> Result<(), String> {
        still()?;
        if let Some((old, _)) = read_file(&self.sram_path).map_err(|e| e.to_string())? {
            self.back_up(&old)?;
        }
        if let Some(d) = self.sram_path.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        crate::fsutil::write_atomic(&self.sram_path, bytes).map_err(|e| e.to_string())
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

    fn set_time(&self, t: u64) {
        set_file_time(&self.sram_path, t);
    }

    fn continue_time(&self) -> Option<u64> {
        // Android's player keeps a Continue state per core (`frozen_phone::namespace`): any `<game>…pstate.auto…`.
        // Some cores keep theirs a folder down (`.cores/<core>/`, DSperate and armGBA).
        let stem = self.sram_path.file_stem()?.to_str()?.to_string();
        let states = self.states.as_ref()?;
        let mut dirs = vec![states.clone()];
        if let Ok(cores) = std::fs::read_dir(states.join(".cores")) {
            dirs.extend(cores.flatten().map(|e| e.path()).filter(|p| p.is_dir()));
        }
        dirs.iter()
            .filter_map(|d| std::fs::read_dir(d).ok())
            .flat_map(|rd| rd.flatten())
            // The states Continue loads: `.pstate.auto(.z)` and their `.taken` form; not retired `.retry` ones, nor the
            // pictures and marks beside them.
            .filter(|e| e.file_name().to_str().is_some_and(|n| n.starts_with(&stem) && [".pstate.auto", ".pstate.auto.z", ".pstate.auto.taken", ".pstate.auto.z.taken"].iter().any(|end| n.ends_with(end))))
            .filter_map(|e| e.metadata().ok().filter(|m| m.is_file()).map(|m| file_time(&m)))
            .max()
    }
}

#[cfg(test)]
#[path = "romm_saves_tests.rs"]
mod tests;
