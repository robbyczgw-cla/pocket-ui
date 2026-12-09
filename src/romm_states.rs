//! RomM Continue sync (docs/ROMM.md "Continue", docs/user/romm.md): the moment Quit kept of a RomM game goes to RomM
//! beside its in-game save (`romm_saves`), and a start on another Pocket that plays the game with the same core lands
//! right in it.
//!
//! * **One per core.** A moment is only ever loaded by the core that wrote it: a gpSP moment is nothing to armGBA,
//!   melonDS's nothing to DSperate. Every upload names its core twice: as RomM's `emulator` and in its file name
//!   ([`file_name`]), so RomM keeps one Continue per game and core (`POST /api/states` replaces the file of the same
//!   name). A start takes only the one of the core it plays with; another core's is left on RomM and never touched here.
//! * **As the card has it.** The file that goes up is the moment as pocket-core wrote it (`state_file`: compressed,
//!   with its own checksums), and its labels say when it was played, its MD5, and the MD5 of the in-game save that goes
//!   with it ([`PLAYED`], [`STATE_MD5`], [`SAVE_MD5`]). Only a moment with all three is ever taken: one another program
//!   put on RomM is left alone.
//! * **With its in-game save.** pocket-core resumes a moment only when the in-game save on the card is the one inside
//!   it (`libretro::Core::resume`: another one counts as newer play). So a moment comes down only when the save here is
//!   the save it was played with, which the save sync brought just before; and one goes up only once its save is on
//!   RomM. Otherwise it waits for the next sync.
//! * **Nothing lost.** A Continue that RomM's newer one replaces becomes the game's Previous quit (under Load), as a Quit
//!   on this Pocket would make it. A download is checked whole (size, MD5, the file's own checksums) and written beside
//!   the Continue first; only a rename puts it in place, and only while no game runs ([`romm_saves::Gate`]). A Continue
//!   that is still in use (taken by a start that didn't end, a crash's retry, a moment whose in-game save didn't reach
//!   the card) or that another core or emulator made is never replaced.
//! * **Size.** Moments up to [`MAX_STATE`] sync (every 2D console's are well under 1 MB; PS1 about 4.5 MB, Saturn 8.8,
//!   N64 16, PSP up to 40 before compression). A bigger one stays on this Pocket.
//! * **Offline.** A moment that couldn't go up waits ([`Game::pending`]) and goes with the next sync of the game. A
//!   download cut off goes on from where it stopped at the next start.
//!
//! Everything here talks to the server or touches files: a worker's job.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::frozen::Mark;
use crate::romm::{Failure, Fetched};
use crate::romm_saves::{self, Ctx};

/// The largest moment that syncs (the file on the card, compressed): every console pocket-core plays fits, a slow
/// Wi-Fi isn't held up by anything bigger.
pub const MAX_STATE: u64 = 48 << 20;
/// The runner whose moments sync: pocket-core (on Android its player, which writes the same files).
pub const EMULATOR: &str = "pocket-core";
/// When the moment was played (the uploading Pocket's clock): the same label as a save's.
pub const PLAYED: &str = romm_saves::PLAYED;
/// The MD5 of the moment's file, as it went up.
pub const STATE_MD5: &str = "pocket-ui state ";
/// The MD5 of the in-game save played with the moment ([`NO_SAVE`]: the game has none).
pub const SAVE_MD5: &str = "pocket-ui save ";
/// A game without an in-game save (or with an empty one).
pub const NO_SAVE: &str = "none";
/// The book of this Pocket's Continue syncs, in `<data>/romm/`.
const BOOK_FILE: &str = "state-sync.json";
/// Downloads and uploads of moments are put together here, in `<data>/romm/`.
const WORK_DIR: &str = "state-work";

/// RomM's name of a game's Continue for `core`: one per game and core.
pub fn file_name(core: &str) -> String {
    format!("pocket-ui-continue-{core}.pstate.auto.z")
}

/// A core's name RomM takes as an emulator's (a folder name there, at most 50 letters) and that can't be mistaken for
/// another's.
pub fn valid_core(core: &str) -> bool {
    !core.is_empty() && core.len() <= 50 && core.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'-' | b'.')) && !core.starts_with('.')
}

/// The word for the in-game save that goes with a moment: its MD5, or [`NO_SAVE`].
pub fn save_word(save: Option<&[u8]>) -> String {
    match save {
        Some(b) if !romm_saves::is_blank(b) => crate::md5::hex(b),
        _ => NO_SAVE.to_string(),
    }
}

// ---- the book -----------------------------------------------------------------------------------------------------

/// A moment to go up: the core whose session wrote it, and the file as it was then.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Pending {
    pub core: String,
    pub size: u64,
    pub time: u64,
}

/// One game's Continue syncs.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Game {
    /// A moment that waits to go up.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pending: Option<Pending>,
    /// Per core: the MD5 of the moment this Pocket and RomM last both had (sent or taken).
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub agreed: BTreeMap<String, String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Book {
    #[serde(default)]
    pub games: BTreeMap<u64, Game>,
    /// When RomM last said it takes no states (an older server, 404 or 405; seconds since 1970): no Continue goes up
    /// for [`ASK_OLDER_AGAIN`] after that, then it is asked once more (the server may have been updated).
    #[serde(default, skip_serializing_if = "is_zero")]
    pub no_states_at: u64,
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

/// How long a RomM that took no states isn't asked again.
pub const ASK_OLDER_AGAIN: u64 = 7 * 86_400;

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

impl Book {
    /// RomM said lately that it takes no states.
    fn romm_takes_none(&self) -> bool {
        self.no_states_at > 0 && now_secs().saturating_sub(self.no_states_at) < ASK_OLDER_AGAIN
    }
}

impl Book {
    pub fn path(data_dir: &Path) -> PathBuf {
        crate::romm::dir(data_dir).join(BOOK_FILE)
    }

    /// An unreadable book is an empty one: nothing waits, nothing was agreed (a moment then goes up once more).
    pub fn load(data_dir: &Path) -> Book {
        std::fs::read(Self::path(data_dir)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }

    fn save(&self, data_dir: &Path) {
        if std::fs::create_dir_all(crate::romm::dir(data_dir)).is_ok() {
            if let Ok(json) = serde_json::to_vec(self) {
                let _ = crate::fsutil::write_atomic(&Self::path(data_dir), &json);
            }
        }
    }

    /// Games whose moment waits to go up.
    pub fn pending(&self) -> Vec<u64> {
        self.games.iter().filter(|(_, g)| g.pending.is_some()).map(|(id, _)| *id).collect()
    }
}

/// One Continue sync at a time in the whole program; the book changes only under it.
static ONE: Mutex<()> = Mutex::new(());

fn update_book(data_dir: &Path, f: impl FnOnce(&mut Book)) {
    let mut book = Book::load(data_dir);
    f(&mut book);
    book.save(data_dir);
}

/// Unpaired: the book and the work folder go with the account.
pub fn forget(data_dir: &Path) {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let _ = std::fs::remove_file(Book::path(data_dir));
    let _ = std::fs::remove_dir_all(crate::romm::dir(data_dir).join(WORK_DIR));
}

// ---- this Pocket's moments ----------------------------------------------------------------------------------------

/// Where one core keeps a game's moments on this Pocket.
#[derive(Clone, Debug)]
pub struct Moments {
    /// The start of their names (`slots::base_for_core_at`; on Android `frozen_phone::namespace`).
    pub base: PathBuf,
    /// The game's file (the mark's identity of it).
    pub rom: PathBuf,
    /// The maker of the moment is noted beside it (`frozen_phone::read_mark`): Android's player, DS, Game Boy Advance.
    pub mark_beside: bool,
}

fn suffixed(p: &Path, suffix: &str) -> PathBuf {
    let mut s = p.as_os_str().to_owned();
    s.push(suffix);
    PathBuf::from(s)
}

impl Moments {
    /// The Continue a start loads (`slots::auto_path`).
    pub fn auto(&self) -> PathBuf {
        crate::slots::auto_path(&self.base)
    }

    /// Other names of a Continue that mean it is in use or unsure: taken by a start, a crash's retry, an older
    /// player's, a moment whose in-game save didn't reach the card. None of them is ever replaced.
    fn busy(&self) -> bool {
        let auto = self.auto();
        let mut names = crate::slots::auto_candidates(&auto, true);
        names.retain(|p| *p != auto);
        names.push(suffixed(&auto, ".battery-unsaved"));
        names.iter().any(|p| std::fs::symlink_metadata(p).is_ok())
    }
}

/// Whether `bytes` are a whole Continue as pocket-core writes it (`state_file`'s compressed form: its header, its length
/// and the checksum of what follows), checked without unpacking it (a big one would take a lot of memory).
fn whole(bytes: &[u8]) -> bool {
    const MAGIC: &[u8; 8] = b"PCKSTZ\x01\0";
    const HEADER: usize = 32;
    if bytes.len() <= HEADER || &bytes[..8] != MAGIC {
        return false;
    }
    let word = |at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap_or([0; 8]));
    let (raw, packed) = (word(8), word(16));
    let crc = u32::from_le_bytes(bytes[28..32].try_into().unwrap_or([0; 4]));
    raw > 0 && raw <= crate::state_file::MAX_STATE as u64 && packed == (bytes.len() - HEADER) as u64 && crc32fast::hash(&bytes[HEADER..]) == crc
}

fn stamp(path: &Path) -> Option<(u64, u64)> {
    let m = std::fs::symlink_metadata(path).ok().filter(|m| m.is_file())?;
    Some((m.len(), m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs()))
}

/// A session of pocket-core with `core` ended (`started`: when it began, seconds since 1970): when it kept a new
/// Continue, that one waits to go up ([`send_pending`]). True when it did.
pub fn note_session(data_dir: &Path, rom_id: u64, core: &str, moments: &Moments, started: u64) -> bool {
    if !valid_core(core) || moments.busy() {
        return false;
    }
    let Some((size, time)) = stamp(&moments.auto()).filter(|(_, t)| *t >= started) else { return false };
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    if Book::load(data_dir).romm_takes_none() {
        return false;
    }
    update_book(data_dir, |b| b.games.entry(rom_id).or_default().pending = Some(Pending { core: core.to_string(), size, time }));
    true
}

// ---- RomM's side --------------------------------------------------------------------------------------------------

/// RomM's Continue of a game for one core, as pocket-ui put it there.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ServerState {
    pub id: u64,
    pub size: u64,
    /// When it was played (the uploading Pocket's label), else when RomM got it.
    pub played: u64,
    pub md5: String,
    pub save: String,
}

#[derive(Deserialize)]
struct StateJson {
    id: u64,
    #[serde(default)]
    file_name: Option<String>,
    #[serde(default)]
    file_size_bytes: Option<u64>,
    #[serde(default)]
    updated_at: Option<String>,
    #[serde(default)]
    emulator: Option<String>,
    #[serde(default)]
    missing_from_fs: Option<bool>,
    #[serde(default)]
    labels: Option<Vec<Option<String>>>,
}

impl StateJson {
    fn label(&self, prefix: &str) -> Option<&str> {
        self.labels.iter().flatten().flatten().find_map(|l| l.strip_prefix(prefix)).map(str::trim)
    }
}

fn is_md5(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn api(server: &str, path: &str) -> String {
    format!("{server}{path}")
}

/// What RomM has of a game's Continue: the one of `core` (only with pocket-ui's labels), and whether there are other
/// cores' (for the log).
fn server_states(ctx: &Ctx, rom_id: u64, core: &str) -> Result<(Option<ServerState>, Vec<String>), Failure> {
    let a = ctx.net.call("GET", &api(ctx.server, &format!("/api/states?rom_id={rom_id}")), Some(ctx.token), None);
    if let Some(f) = Failure::of_status(a.status) {
        return Err(f);
    }
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&a.body).map_err(|_| Failure::NotRomm)?;
    let rows: Vec<StateJson> = rows.into_iter().filter_map(|r| serde_json::from_value(r).ok()).collect();
    let name = file_name(core);
    let others = rows
        .iter()
        .filter_map(|r| r.file_name.as_deref()?.strip_prefix("pocket-ui-continue-")?.strip_suffix(".pstate.auto.z").map(str::to_string))
        .filter(|c| c != core)
        .collect();
    let ours = rows
        .into_iter()
        // The core named both ways, the file there and not empty, and every label pocket-ui puts on it.
        .filter(|r| r.file_name.as_deref() == Some(name.as_str()) && r.emulator.as_deref() == Some(core) && r.missing_from_fs != Some(true))
        .filter_map(|r| {
            let md5 = r.label(STATE_MD5).filter(|m| is_md5(m))?.to_ascii_lowercase();
            let save = r.label(SAVE_MD5).filter(|m| *m == NO_SAVE || is_md5(m))?.to_ascii_lowercase();
            let updated = r.updated_at.as_deref().and_then(romm_saves::parse_time).unwrap_or(0);
            let played = r.label(PLAYED).and_then(romm_saves::parse_time).unwrap_or(updated);
            let size = r.file_size_bytes.filter(|s| *s > 0)?;
            Some((updated, ServerState { id: r.id, size, played, md5, save }))
        })
        .max_by_key(|(updated, s)| (*updated, s.id))
        .map(|(_, s)| s);
    Ok((ours, others))
}

// ---- after a game: up ---------------------------------------------------------------------------------------------

/// A RomM that has no such request (404, 405): a server older than what the Continue sync needs.
fn older_romm(status: u16) -> bool {
    matches!(status, 404 | 405)
}

/// What a Continue's upload did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Up {
    /// Nothing waits (or the one that waited is RomM's already).
    Nothing,
    /// It went up.
    Sent,
    /// Its in-game save isn't on RomM yet: it goes after that one.
    Held,
    /// RomM couldn't be asked or took it only in part: it goes with the next sync.
    Waiting(Failure),
    /// It stays on this Pocket for good (too big, changed since, unreadable): why, for the log.
    Dropped(String),
}

/// The moment that waits for game `rom_id` goes to RomM when its in-game save (`save`, [`save_word`]) is there
/// (`save_on_romm`). `moments`: where a core keeps the game's moments.
pub fn send_pending(ctx: &Ctx, rom_id: u64, moments: &dyn Fn(&str) -> Option<Moments>, save: &str, save_on_romm: bool) -> Up {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let Some(p) = Book::load(ctx.data_dir).games.get(&rom_id).and_then(|g| g.pending.clone()) else { return Up::Nothing };
    if !(ctx.wanted)() {
        return Up::Nothing;
    }
    let drop = |why: String| {
        update_book(ctx.data_dir, |b| {
            if let Some(g) = b.games.get_mut(&rom_id) {
                g.pending = None;
            }
        });
        Up::Dropped(why)
    };
    let Some(m) = moments(&p.core).filter(|_| valid_core(&p.core)) else { return drop("no place for its moments".into()) };
    let auto = m.auto();
    // Another session (or a download) changed it since: that one is noted on its own.
    if stamp(&auto) != Some((p.size, p.time)) || m.busy() {
        return drop("the Continue changed since".into());
    }
    if p.size > MAX_STATE {
        return drop(format!("{} bytes, more than a Continue that syncs", p.size));
    }
    let bytes = match std::fs::read(&auto) {
        Ok(b) => b,
        Err(e) => return drop(e.to_string()),
    };
    // Never a damaged moment: the file's own checksum first.
    if !whole(&bytes) {
        return drop("the Continue doesn't read back".into());
    }
    let md5 = crate::md5::hex(&bytes);
    if Book::load(ctx.data_dir).games.get(&rom_id).and_then(|g| g.agreed.get(&p.core)) == Some(&md5) {
        update_book(ctx.data_dir, |b| b.games.entry(rom_id).or_default().pending = None);
        return Up::Nothing;
    }
    if !save_on_romm {
        return Up::Held;
    }
    // Nothing goes up while a game runs (it may be writing a newer one right now).
    if ctx.gate.ticket().is_none() {
        return Up::Waiting(Failure::Stopped);
    }
    let dir = crate::romm::dir(ctx.data_dir).join(WORK_DIR);
    let file = dir.join(format!("up-{rom_id}"));
    if std::fs::create_dir_all(&dir).is_err() || crate::fsutil::write_atomic(&file, &bytes).is_err() {
        return Up::Waiting(Failure::CantWrite);
    }
    let url = api(ctx.server, &format!("/api/states?rom_id={rom_id}&emulator={}", crate::romm::encode_segment(&p.core)));
    let a = ctx.net.upload(&url, ctx.token, "stateFile", &file_name(&p.core), &file);
    let _ = std::fs::remove_file(&file);
    // A RomM without states (older than them, or the game gone there): asking again after every game changes nothing.
    if older_romm(a.status) {
        update_book(ctx.data_dir, |b| b.no_states_at = now_secs());
        return drop(format!("RomM takes no states here ({})", a.status));
    }
    if let Some(f) = Failure::of_status(a.status) {
        return Up::Waiting(f);
    }
    let Ok(row) = serde_json::from_slice::<StateJson>(&a.body) else { return Up::Waiting(Failure::NotRomm) };
    // The labels after the bytes: until they are there, the MD5 of the last upload doesn't match and no Pocket takes it.
    let mut labels: Vec<String> = row.labels.iter().flatten().flatten().filter(|l| !l.starts_with("pocket-ui ")).cloned().collect();
    labels.push(format!("{PLAYED}{}", romm_saves::iso_utc(p.time)));
    labels.push(format!("{STATE_MD5}{md5}"));
    labels.push(format!("{SAVE_MD5}{save}"));
    let body = serde_json::json!({ "labels": labels }).to_string();
    let put = ctx.net.call("PUT", &api(ctx.server, &format!("/api/states/{}/labels", row.id)), Some(ctx.token), Some(&body));
    // A RomM whose states take no labels: no Pocket would ever take this Continue, so it isn't sent again either.
    if older_romm(put.status) {
        update_book(ctx.data_dir, |b| b.no_states_at = now_secs());
        return drop(format!("RomM keeps no labels on states ({})", put.status));
    }
    if let Some(f) = Failure::of_status(put.status) {
        return Up::Waiting(f);
    }
    update_book(ctx.data_dir, |b| {
        let g = b.games.entry(rom_id).or_default();
        g.pending = None;
        g.agreed.insert(p.core.clone(), md5);
        b.no_states_at = 0;
    });
    Up::Sent
}

// ---- before a start: down -----------------------------------------------------------------------------------------

/// Why RomM's Continue doesn't come.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Skip {
    /// RomM has none for this core (`others`: the cores it has one of).
    NoneForCore { others: Vec<String> },
    /// The one here is newer play, or RomM's is one this Pocket had already.
    NotNewer,
    /// The in-game save here isn't the one played with it: pocket-core would not resume it.
    OtherSave,
    /// The Continue here is another core's or emulator's, or its maker isn't known.
    OtherMaker,
    /// The Continue here is in use (taken by a start, a crash's retry, its save not on the card).
    InUse,
    /// More than [`MAX_STATE`].
    TooBig,
    /// Not a runner whose moments sync, or Hardcore.
    NotHere,
}

/// What a start's Continue sync did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Down {
    /// RomM's Continue is the one here already.
    Same,
    /// RomM's newer Continue is in place: the start lands in it.
    Came,
    Skipped(Skip),
    /// RomM couldn't be asked, or the download broke off (it goes on next time).
    Waiting(Failure),
    /// A game started meanwhile, or the start stopped waiting: nothing was written.
    Late,
    /// The card refused the write, or RomM's file wasn't whole: nothing changed here.
    Failed(String),
}

/// Whether the maker of the Continue here is `core` on pocket-core, as far as the marks say. `recents`: the mark the
/// recent games keep (`frozen::Game::mark`). `ours`: the Continue here is the very one this Pocket sent or took for
/// `core`. Any other Continue without a mark is nobody's for sure.
fn maker_is(core: &str, m: &Moments, recents: Option<&Mark>, has_moment: bool, ours: bool) -> bool {
    let same = |mark: &Mark| mark.emulator == EMULATOR && mark.core == core;
    let beside = m.mark_beside.then(|| crate::frozen_phone::read_mark(&m.base)).flatten();
    if beside.as_ref().is_some_and(|b| !same(b)) || recents.is_some_and(|r| !same(r)) {
        return false;
    }
    !has_moment || ours || beside.is_some() || recents.is_some()
}

/// Before game `rom_id` starts with `core` on pocket-core: RomM's Continue of that core comes when it is newer play
/// than the one here and goes with the in-game save here (`save`, [`save_word`]); the one here becomes Previous quit.
/// `stop`: the start stopped waiting (the download keeps what it has for next time).
pub fn before_start(ctx: &Ctx, rom_id: u64, core: &str, m: &Moments, recents: Option<&Mark>, save: &str, stop: &AtomicBool) -> Down {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    if !valid_core(core) {
        return Down::Skipped(Skip::NotHere);
    }
    if !(ctx.wanted)() {
        return Down::Same;
    }
    let Some(ticket) = ctx.gate.ticket() else { return Down::Late };
    let auto = m.auto();
    let here = stamp(&auto);
    if m.busy() {
        return Down::Skipped(Skip::InUse);
    }
    let local_md5 = here.and_then(|_| crate::md5::file_hex(&auto).ok());
    let agreed = Book::load(ctx.data_dir).games.get(&rom_id).and_then(|g| g.agreed.get(core).cloned());
    if !maker_is(core, m, recents, here.is_some(), local_md5.is_some() && local_md5 == agreed) {
        return Down::Skipped(Skip::OtherMaker);
    }
    let s = match server_states(ctx, rom_id, core) {
        Ok((Some(s), _)) => s,
        Ok((None, others)) => return Down::Skipped(Skip::NoneForCore { others }),
        Err(f) => return Down::Waiting(f),
    };
    if local_md5.as_deref() == Some(s.md5.as_str()) {
        if agreed.as_deref() != Some(s.md5.as_str()) {
            update_book(ctx.data_dir, |b| {
                b.games.entry(rom_id).or_default().agreed.insert(core.to_string(), s.md5.clone());
            });
        }
        return Down::Same;
    }
    // RomM's is one this Pocket sent or took already: the one here is later play.
    if agreed.as_deref() == Some(s.md5.as_str()) {
        return Down::Skipped(Skip::NotNewer);
    }
    if here.is_some_and(|(_, t)| romm_saves::ours_newer(t, s.played)) {
        return Down::Skipped(Skip::NotNewer);
    }
    if s.save != save {
        return Down::Skipped(Skip::OtherSave);
    }
    if s.size > MAX_STATE {
        return Down::Skipped(Skip::TooBig);
    }
    let bytes = match download(ctx, &s, stop) {
        Ok(b) => b,
        Err(d) => return d,
    };
    // The mark of the game's file here, worked out before anything moves (it reads the file).
    let mark = if m.mark_beside {
        match Mark::new(EMULATOR, core, &m.rom, None) {
            Some(mark) => Some(mark),
            None => return Down::Failed("the game's file can't be read".into()),
        }
    } else {
        None
    };
    // Written beside the Continue first, whole and read back; only a rename puts it in place.
    let staged = auto.with_file_name(format!(".pocket-ui-romm-{rom_id}.part"));
    if let Err(e) = stage(&staged, &bytes, s.played) {
        let _ = std::fs::remove_file(&staged);
        return Down::Failed(e.to_string());
    }
    let put = romm_saves::gate_write(ctx.gate, ticket, || {
        // Still the Continue the sync decided on, still wanted.
        if !(ctx.wanted)() || stamp(&auto) != here || m.busy() {
            return Err(None);
        }
        install(&auto, &staged, &m.base, mark.as_ref()).map_err(Some)
    });
    let _ = std::fs::remove_file(&staged);
    match put {
        None | Some(Err(None)) => Down::Late,
        Some(Err(Some(e))) => Down::Failed(e.to_string()),
        Some(Ok(())) => {
            update_book(ctx.data_dir, |b| {
                let g = b.games.entry(rom_id).or_default();
                g.agreed.insert(core.to_string(), s.md5.clone());
                // The moment that waited to go up is Previous quit now; RomM's is newer.
                if g.pending.as_ref().is_some_and(|p| p.core == core) {
                    g.pending = None;
                }
            });
            Down::Came
        }
    }
}

/// RomM's Continue `s`, whole: its size, its MD5, and the file's own checksums. A part that broke off stays for the
/// next try (its name carries the MD5, so it is only ever continued with the same file).
fn download(ctx: &Ctx, s: &ServerState, stop: &AtomicBool) -> Result<Vec<u8>, Down> {
    let dir = crate::romm::dir(ctx.data_dir).join(WORK_DIR);
    std::fs::create_dir_all(&dir).map_err(|e| Down::Failed(e.to_string()))?;
    let name = format!("down-{}-{}.part", s.id, s.md5);
    // Only one part at a time: an older one is of a Continue RomM no longer has.
    for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
        if e.file_name().to_str().is_some_and(|n| n.starts_with("down-") && n != name) {
            let _ = std::fs::remove_file(e.path());
        }
    }
    let part = dir.join(&name);
    let have = std::fs::metadata(&part).map_or(0, |m| m.len());
    if have > s.size {
        let _ = std::fs::remove_file(&part);
    }
    if have != s.size {
        let url = api(ctx.server, &format!("/api/states/{}/content", s.id));
        match ctx.net.fetch(&url, ctx.token, &part, s.size, stop, &|_| {}) {
            Fetched::Done => {}
            Fetched::Stopped => return Err(Down::Late),
            Fetched::Status(code) => {
                let _ = std::fs::remove_file(&part);
                return Err(Down::Waiting(Failure::of_status(code).unwrap_or(Failure::Server(code))));
            }
            Fetched::Unreachable => return Err(Down::Waiting(Failure::Unreachable)),
            Fetched::NoSpace | Fetched::CantWrite => return Err(Down::Failed("the Continue couldn't be written to the card".into())),
            Fetched::Broke => return Err(Down::Waiting(Failure::Broke)),
        }
    }
    let complete = std::fs::metadata(&part).is_ok_and(|m| m.len() == s.size);
    let bytes = if complete { std::fs::read(&part).map_err(|e| Down::Failed(e.to_string()))? } else { Vec::new() };
    let _ = std::fs::remove_file(&part);
    // The size and MD5 RomM's labels give, and a moment that reads back (pocket-ui's format, its checksums).
    if crate::md5::hex(&bytes) != s.md5 || !whole(&bytes) {
        return Err(Down::Waiting(Failure::WrongSize));
    }
    Ok(bytes)
}

fn sync_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::File::open(dir)?.sync_all()
}

/// `bytes` at `path`, on the card and read back as written, with the time it was played.
fn stage(path: &Path, bytes: &[u8], played: u64) -> std::io::Result<()> {
    use std::io::Write;
    if let Some(d) = path.parent() {
        std::fs::create_dir_all(d)?;
    }
    let _ = std::fs::remove_file(path);
    let mut f = std::fs::File::options().write(true).create_new(true).open(path)?;
    f.write_all(bytes)?;
    if played >= romm_saves::CLOCK_SET {
        f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(played))?;
    }
    f.sync_all()?;
    drop(f);
    if std::fs::read(path)? != bytes {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "the Continue didn't read back as written"));
    }
    Ok(())
}

/// Puts the staged Continue in place: the one here (and its picture) becomes Previous quit first, as a Quit makes it;
/// then the mark (when kept beside), then one rename. Only renames: quick under the gate.
fn install(auto: &Path, staged: &Path, base: &Path, mark: Option<&Mark>) -> std::io::Result<()> {
    let picture = crate::slots::preview_path(auto);
    if auto.is_file() {
        let prev = crate::slots::prev_path(auto);
        let prev_picture = crate::slots::preview_path(&prev);
        std::fs::rename(auto, &prev)?;
        if std::fs::rename(&picture, &prev_picture).is_err() {
            let _ = std::fs::remove_file(&prev_picture);
        }
    }
    // A picture of an older moment isn't this one's.
    let _ = std::fs::remove_file(&picture);
    if let Some(mark) = mark {
        crate::frozen_phone::write_mark(base, mark);
    }
    std::fs::rename(staged, auto)?;
    if let Some(d) = auto.parent() {
        sync_dir(d)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "romm_states_tests.rs"]
mod tests;
