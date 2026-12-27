//! RomM Continue sync (docs/ROMM.md "Continue", docs/user/romm.md): the moment Quit kept of a RomM game goes to RomM
//! beside its in-game save (`romm_saves`), and a start on another Pocket that plays the game with the same core lands
//! right in it.
//!
//! * **One per core.** A moment is only ever loaded by the core that wrote it: a gpSP moment is nothing to armGBA,
//!   melonDS's nothing to DSperate. Every upload names its core twice: as RomM's `emulator` and in its file name
//!   ([`file_name`]), so RomM keeps one Continue per game and core (`POST /api/states` replaces the file of the same
//!   name). A start takes only the one of the core it plays with; another core's is left on RomM and never touched here.
//! * **As the core wrote it.** The file that goes up is the moment itself, a plain libretro state ([`file_name`]: the
//!   Continue on the card unpacked, `state_file`). Its labels say when it was played, its MD5, and the MD5 of the
//!   in-game save that goes with it ([`PLAYED`], [`STATE_MD5`], [`SAVE_MD5`]). Only a moment with all three is ever
//!   taken: one another program put on RomM is left alone. One a Pocket on 0.10 or 0.11 sent (the card's compressed
//!   file, [`packed_file_name`]) still comes down.
//! * **Named for pocket-core, not for a browser core.** A libretro state only loads in the very build of the core that
//!   wrote it, and the cores of RomM's player in the browser are other builds under the same names (its Game Boy core
//!   takes 35029 bytes where pocket-core's Gambatte writes 35074; it refuses the moment without a word, and RomM still
//!   says the state loaded). RomM offers a state to its player whenever the state's `core` (or else its `emulator`)
//!   names the player's core, so a Continue goes up with both set to [`EMULATOR`] ([`ROMM_RUNNER`]): RomM lists it as
//!   another emulator's and never boots into it. Its core is in its file name ([`file_name`]), which is what a Pocket
//!   reads ([`core_of`]). An upload under the same name sets both fields anew, so a Continue an earlier version sent
//!   under its core's name is named this way at its next upload.
//! * **Its own switch.** Settings → Games → RomM → Sync Continue states (`settings::romm_states`, On unless switched off):
//!   Off, no Continue goes up or comes down, and the in-game saves sync as before (`romm_saves`).
//! * **With its in-game save.** pocket-core resumes a moment only when the in-game save on the card is the one inside
//!   it (`libretro::Core::resume`: another one counts as newer play). So a moment comes down only when the save here is
//!   the save it was played with, which the save sync brought just before; and one goes up only once its save is on
//!   RomM. Otherwise it waits for the next sync.
//! * **Nothing lost.** A Continue that RomM's newer one replaces becomes the game's Previous quit (under Load), as a Quit
//!   on this Pocket would make it. A download is checked whole (size, MD5, an old one's own checksums), packed as the
//!   card keeps a Continue and written beside it first; only a rename puts it in place, and only while no game runs
//!   ([`romm_saves::Gate`]). A Continue that is still in use (taken by a start that didn't end, a crash's retry, a
//!   moment whose in-game save didn't reach the card) or that another core or emulator made is never replaced.
//! * **Its disc.** A Continue of a game of several files names the file it was played from ([`FILE_ID`]: RomM's id of
//!   the launched disc sheet or playlist). A start of another file of the game (another disc, a Pocket whose system
//!   picks another start file) never takes it, nor a snapshot bank state of the same id: RomM keeps it, and the sync
//!   counts it among the states Continue can't load. A Continue without that label (a game of one file, or one a Pocket
//!   before it sent) stays the game's, as before: it still only comes with the very core and in-game save it was
//!   played with.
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

/// The largest moment that syncs (the file on the card, and the moment that goes up): every console pocket-core plays
/// fits, a slow Wi-Fi isn't held up by anything bigger.
pub const MAX_STATE: u64 = 48 << 20;
/// The runner whose moments sync: pocket-core (on Android its player, which writes the same files).
pub const EMULATOR: &str = "pocket-core";
/// What a Continue's upload names as its `emulator` and `core` on RomM: pocket-core, never a libretro core's name. RomM
/// offers a state to its player in the browser when either names the player's core, and that core (another build of it)
/// can't load pocket-core's moment.
pub const ROMM_RUNNER: &str = EMULATOR;
/// When the moment was played (the uploading Pocket's clock): the same label as a save's.
pub const PLAYED: &str = romm_saves::PLAYED;
/// The MD5 of the moment's file, as it went up.
pub const STATE_MD5: &str = "pocket-ui state ";
/// The MD5 of the in-game save played with the moment ([`NO_SAVE`]: the game has none).
pub const SAVE_MD5: &str = "pocket-ui save ";
/// RomM's id of the game file a Continue of a game of several files was played from (the launched disc's sheet or
/// playlist, `RomFileHint::file_id`). A game of one file has none.
pub const FILE_ID: &str = "pocket-ui file ";
/// A game without an in-game save (or with an empty one).
pub const NO_SAVE: &str = "none";
/// The book of this Pocket's Continue syncs, in `<data>/romm/`.
const BOOK_FILE: &str = "state-sync.json";
/// Downloads and uploads of moments are put together here, in `<data>/romm/`.
const WORK_DIR: &str = "state-work";

/// RomM's name of a game's Continue for `core`: one per game and core, a libretro state as the core wrote it.
pub fn file_name(core: &str) -> String {
    format!("{PREFIX}{core}{RAW}")
}

/// The name a Pocket on 0.10 or 0.11 gives it: the Continue file as on the card (`state_file`'s compressed form).
pub fn packed_file_name(core: &str) -> String {
    format!("{PREFIX}{core}{PACKED}")
}

const PREFIX: &str = "pocket-ui-continue-";
const RAW: &str = ".state";
const PACKED: &str = ".pstate.auto.z";

/// The core a Continue's name on RomM is of, either way it went up.
fn core_of(name: &str) -> Option<&str> {
    let rest = name.strip_prefix(PREFIX)?;
    rest.strip_suffix(PACKED).or_else(|| rest.strip_suffix(RAW)).filter(|c| valid_core(c))
}

/// The switch (Settings → Games → RomM → Sync Continue states, as saved) and the save sync's say (`Ctx::wanted`).
fn states_wanted(ctx: &Ctx) -> bool {
    crate::settings::romm_states(ctx.data_dir) && (ctx.wanted)()
}

/// When Sync Continue states last went Off in this program, per data folder: the time (seconds since 1970) and how many
/// times it went Off so far, the epoch ([`switched_off`]).
static OFF_AT: Mutex<BTreeMap<PathBuf, (u64, u64)>> = Mutex::new(BTreeMap::new());

/// Sync Continue states went Off (settings.json says so already): a sync under way stops before its next request, and a
/// moment kept until now never goes up, even when the switch is On again before its turn ([`forget_pending`] clears the
/// book of them on a worker). The time it went Off.
///
/// Every Off starts a new epoch: a sync that began before it never sends another request, puts labels on or puts a
/// Continue in place, even when the switch is On again by then ([`still_allowed`]).
pub fn switched_off(data_dir: &Path) -> u64 {
    let at = now_secs();
    let mut offs = OFF_AT.lock().unwrap_or_else(|e| e.into_inner());
    let e = offs.entry(data_dir.to_path_buf()).or_insert((0, 0));
    *e = (at, e.1 + 1);
    at
}

fn off_at(data_dir: &Path) -> u64 {
    OFF_AT.lock().unwrap_or_else(|e| e.into_inner()).get(data_dir).map_or(0, |o| o.0)
}

/// How many times Sync Continue states went Off in this program for `data_dir`: a sync notes it when it begins.
fn epoch(data_dir: &Path) -> u64 {
    OFF_AT.lock().unwrap_or_else(|e| e.into_inner()).get(data_dir).map_or(0, |o| o.1)
}

/// A sync that began in `epoch` may go on: the switch On as saved, the save sync still wants it, and the switch didn't go
/// Off since it began (Off and On again in between still ends it). Asked right before every request to RomM, before the
/// labels go on and, under the gate, before a Continue is put in place.
fn still_allowed(ctx: &Ctx, began: u64) -> bool {
    states_wanted(ctx) && epoch(ctx.data_dir) == began
}

/// After [`switched_off`] at `at` (on a worker: it waits for a sync under way): the moments kept until then no longer
/// wait to go up.
pub fn forget_pending(data_dir: &Path, at: u64) {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut book = Book::load(data_dir);
    let mut changed = false;
    for g in book.games.values_mut() {
        if g.pending.as_ref().is_some_and(|p| p.time <= at) {
            g.pending = None;
            changed = true;
        }
    }
    if changed {
        book.save(data_dir);
    }
}

/// The moment that waits (kept at `kept`) may still go up: the switch On as saved and not switched Off since it was kept.
fn may_send(ctx: &Ctx, kept: u64) -> bool {
    crate::settings::romm_states(ctx.data_dir) && kept > off_at(ctx.data_dir)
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
        crate::romm_pairing::load_book(data_dir, &Self::path(data_dir))
    }

    fn save(&self, data_dir: &Path) {
        if std::fs::create_dir_all(crate::romm::dir(data_dir)).is_ok() {
            if let Ok(json) = crate::romm_pairing::book_bytes(data_dir, self) {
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
pub(crate) static ONE: Mutex<()> = Mutex::new(());

fn update_book(data_dir: &Path, f: impl FnOnce(&mut Book)) {
    let mut book = Book::load(data_dir);
    f(&mut book);
    book.save(data_dir);
}

/// Unpaired: the book and the work folder go with the account.
pub fn forget(data_dir: &Path) {
    let one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    forget_locked(data_dir, &one);
}

pub(crate) fn forget_locked(data_dir: &Path, _one: &std::sync::MutexGuard<'_, ()>) {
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

/// The size of the moment in `bytes` when they are a whole Continue as pocket-core writes it (`state_file`'s compressed
/// form: its header, its length and the checksum of what follows), checked without unpacking it (a big one would take a
/// lot of memory).
fn whole(bytes: &[u8]) -> Option<u64> {
    const MAGIC: &[u8; 8] = b"PCKSTZ\x01\0";
    const HEADER: usize = 32;
    if bytes.len() <= HEADER || &bytes[..8] != MAGIC {
        return None;
    }
    let word = |at: usize| u64::from_le_bytes(bytes[at..at + 8].try_into().unwrap_or([0; 8]));
    let (raw, packed) = (word(8), word(16));
    let crc = u32::from_le_bytes(bytes[28..32].try_into().unwrap_or([0; 4]));
    let ok = raw > 0 && raw <= crate::state_file::MAX_STATE as u64 && packed == (bytes.len() - HEADER) as u64 && crc32fast::hash(&bytes[HEADER..]) == crc;
    ok.then_some(raw)
}

/// The moment inside a Continue file's bytes (`state_file`'s compressed form), unpacked whole and checked by its own
/// checksums, only when it is at most [`MAX_STATE`]: the size its header gives is checked before anything is unpacked, so
/// a file that claims a huge moment (damaged, or made to fill the memory) costs nothing.
fn moment_of(file: &[u8]) -> Option<Vec<u8>> {
    whole(file).filter(|raw| *raw <= MAX_STATE)?;
    crate::state_file::unpack_packed(file).ok().filter(|raw| raw.len() as u64 <= MAX_STATE)
}

/// The file at `path`, read from one open handle and at most `max` bytes of it: None when it holds more (it may have grown
/// since its size was looked at).
fn read_at_most(path: &Path, max: u64) -> std::io::Result<Option<Vec<u8>>> {
    use std::io::Read;
    let mut bytes = Vec::new();
    std::fs::File::open(path)?.take(max + 1).read_to_end(&mut bytes)?;
    Ok((bytes.len() as u64 <= max).then_some(bytes))
}

/// The Continue here as a label on RomM may name it: the MD5 of the file on the card (what 0.10 and 0.11 sent and took)
/// and of the moment in it (what goes up now).
struct Here {
    file: String,
    moment: Option<String>,
}

impl Here {
    fn of(auto: &Path, size: u64) -> Option<Here> {
        let bytes = match (size <= MAX_STATE).then(|| read_at_most(auto, MAX_STATE)) {
            Some(read) => read.ok()?,
            None => None,
        };
        let Some(bytes) = bytes else { return Some(Here { file: crate::md5::file_hex(auto).ok()?, moment: None }) };
        let file = crate::md5::hex(&bytes);
        let moment = moment_of(&bytes).map(|raw| crate::md5::hex(&raw));
        Some(Here { file, moment })
    }

    fn is(&self, md5: &str) -> bool {
        self.file == md5 || self.moment.as_deref() == Some(md5)
    }
}

fn stamp(path: &Path) -> Option<(u64, u64)> {
    let m = std::fs::symlink_metadata(path).ok().filter(|m| m.is_file())?;
    Some((m.len(), m.modified().ok()?.duration_since(std::time::UNIX_EPOCH).ok()?.as_secs()))
}

/// A session of pocket-core with `core` ended (`started`: when it began, seconds since 1970): when it kept a new
/// Continue, that one waits to go up ([`send_pending`]). True when it did.
pub fn note_session(data_dir: &Path, rom_id: u64, core: &str, moments: &Moments, started: u64) -> bool {
    if !valid_core(core) || moments.busy() || !crate::settings::romm_states(data_dir) {
        return false;
    }
    let Some((size, time)) = stamp(&moments.auto()).filter(|(_, t)| *t >= started) else { return false };
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    if Book::load(data_dir).romm_takes_none() || !crate::settings::romm_states(data_dir) {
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
    /// The Continue file as on the card (a 0.10 or 0.11 Pocket's, [`packed_file_name`]), not the moment as the core
    /// wrote it.
    pub packed: bool,
}

/// Normalizes a core or emulator identifier so casing, `_libretro` suffixes, and exact RetroArch/RomM aliases of the
/// same libretro core match cleanly without ever aliasing different, state-incompatible cores.
pub(crate) fn canonical_core(raw: &str) -> String {
    let mut s: String = raw
        .trim()
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c == ' ' || c == '-' { '_' } else { c })
        .collect();
    while s.contains("__") {
        s = s.replace("__", "_");
    }
    for ext in [".so", ".dll", ".dylib"] {
        if let Some(stripped) = s.strip_suffix(ext) {
            s = stripped.to_string();
            break;
        }
    }
    if let Some(stripped) = s.strip_suffix("_libretro_android") {
        s = stripped.to_string();
    } else if let Some(stripped) = s.strip_suffix("_libretro") {
        s = stripped.to_string();
    }
    match s.as_str() {
        "beetle_pce_fast" | "mednafen_pce_fast" => "beetle_pce_fast".into(),
        "beetle_supergrafx" | "mednafen_supergrafx" => "beetle_supergrafx".into(),
        "beetle_ngp" | "mednafen_ngp" | "beetle_neopop" => "beetle_ngp".into(),
        "beetle_wswan" | "mednafen_wswan" | "beetle_wonderswan" => "beetle_wswan".into(),
        "beetle_vb" | "mednafen_vb" => "beetle_vb".into(),
        "beetle_psx" | "mednafen_psx" => "beetle_psx".into(),
        "beetle_psx_hw" | "mednafen_psx_hw" => "beetle_psx_hw".into(),
        "beetle_saturn" | "mednafen_saturn" => "beetle_saturn".into(),
        "pcsx_rearmed" => "pcsx_rearmed".into(),
        "melondsds" | "melonds_ds" => "melondsds".into(),
        "mupen64plus_next" => "mupen64plus_next".into(),
        "fbneo" | "finalburn_neo" => "fbneo".into(),
        "dosbox_pure" => "dosbox_pure".into(),
        "genesis_plus_gx" => "genesis_plus_gx".into(),
        _ => s,
    }
}

fn cores_match(a: &str, b: &str) -> bool {
    let ca = canonical_core(a);
    !ca.is_empty() && ca == canonical_core(b)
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
    core: Option<String>,
    #[serde(default)]
    missing_from_fs: Option<bool>,
    #[serde(default)]
    labels: Option<Vec<Option<String>>>,
}

impl StateJson {
    fn label(&self, prefix: &str) -> Option<&str> {
        self.labels.iter().flatten().flatten().find_map(|l| l.strip_prefix(prefix)).map(str::trim)
    }

    /// The game file this Continue was played from ([`FILE_ID`]), when its labels name one.
    fn file_id(&self) -> Option<u64> {
        self.label(FILE_ID).and_then(|id| id.parse::<u64>().ok()).filter(|&id| id > 0)
    }

    /// A pocket-ui Continue's core is the one its file name names ([`core_of`]; its `core` and `emulator` say pocket-core,
    /// [`ROMM_RUNNER`], or the core itself when an earlier version sent it), as long as neither field names another core.
    /// Any other row's core is what its fields say.
    fn matches_core(&self, core: &str) -> bool {
        let meta = meta_names_core(self.core.as_deref(), self.emulator.as_deref(), core);
        match self.file_name.as_deref().and_then(core_of) {
            Some(named) => cores_match(named, core) && meta != Some(false),
            None => meta == Some(true),
        }
    }

    fn named_other_core(&self, core: &str) -> Option<String> {
        if let Some(c) = self.file_name.as_deref().and_then(core_of) {
            return (!cores_match(c, core)).then(|| canonical_core(c));
        }
        let raw = named_core(self.core.as_deref()).or_else(|| named_core(self.emulator.as_deref()))?;
        let canon = canonical_core(raw);
        (!canon.is_empty() && !cores_match(&canon, core)).then_some(canon)
    }
}

/// A frontend's name in a state's `emulator` field: it says which program sent the state, not which core made it.
fn is_frontend(name: &str) -> bool {
    let n = name.trim();
    ["retroarch", "pocket-ui", EMULATOR].iter().any(|f| n.eq_ignore_ascii_case(f))
}

/// A core named by a state's `core` or `emulator` field (empty and frontend names name none).
fn named_core(field: Option<&str>) -> Option<&str> {
    field.map(str::trim).filter(|f| !f.is_empty() && !is_frontend(f) && !canonical_core(f).is_empty())
}

/// What a state's own `core` and `emulator` metadata say about `core`: `Some(true)` when they name it and nothing in
/// them names another core, `Some(false)` when either names another core (a matching `emulator` never outweighs a
/// different `core`, and the other way round), None when they name no core at all. A state is only ever loaded on
/// `Some(true)` metadata or, for a snapshot bank entry, under a bank key of the same core with no conflicting metadata.
fn meta_names_core(core_field: Option<&str>, emulator_field: Option<&str>, core: &str) -> Option<bool> {
    let named: Vec<&str> = [named_core(core_field), named_core(emulator_field)].into_iter().flatten().collect();
    if named.is_empty() {
        return None;
    }
    Some(named.iter().all(|n| cores_match(n, core)))
}

fn is_md5(s: &str) -> bool {
    s.len() == 32 && s.bytes().all(|b| b.is_ascii_hexdigit())
}

fn api(server: &str, path: &str) -> String {
    format!("{server}{path}")
}

struct ServerStates {
    candidates: Vec<ServerState>,
    others: Vec<String>,
    foreign_states: usize,
}

/// What a snapshot bank entry is to a start with `core`.
#[derive(Debug, PartialEq, Eq)]
enum BankFit {
    /// The bank key, the entry's own metadata and its `/api/states` row all name `core` (or name nothing else).
    Ours,
    /// Another core's state (by its bank key): said in the log.
    Other(String),
    /// Under `core`'s key but its own metadata (or its row's) names another core: never loaded.
    Conflict,
}

fn bank_state_fits(st: &romm_saves::SnapshotBankState, row: Option<&StateJson>, core: &str) -> BankFit {
    if !cores_match(&st.core, core) {
        let canon = canonical_core(&st.core);
        return if canon.is_empty() { BankFit::Conflict } else { BankFit::Other(canon) };
    }
    let own = meta_names_core(st.core_meta.as_deref(), st.emulator_meta.as_deref(), core);
    let of_row = row.and_then(|r| meta_names_core(r.core.as_deref(), r.emulator.as_deref(), core));
    if own == Some(false) || of_row == Some(false) {
        return BankFit::Conflict;
    }
    BankFit::Ours
}

/// What RomM has of a game's Continue: pocket-ui Continue rows in `/api/states`, latest play first, along with the other
/// cores and the states Continue can't load on RomM (other programs' rows, RomM 5.5+ snapshot state banks), for honest
/// UI reporting.
///
/// Both forms count, and by when they were played, not by when RomM got them: a Pocket on 0.11 that comes back online
/// sends its older Continue (`.pstate.auto.z`) after a newer plain one went up, and RomM's newer time must not put the
/// older play on top. When the first doesn't fit (another in-game save, too big, damaged), the next one may.
fn server_states(ctx: &Ctx, rom_id: u64, rom_file: Option<&romm_saves::RomFileHint>, core: &str) -> Result<ServerStates, Failure> {
    let a = ctx.net.call("GET", &api(ctx.server, &format!("/api/states?rom_id={rom_id}")), Some(ctx.token), None);
    if let Some(f) = a.failure() {
        return Err(f);
    }
    let rows: Vec<serde_json::Value> = serde_json::from_slice(&a.body).map_err(|_| Failure::NotRomm)?;
    let rows: Vec<StateJson> = rows.into_iter().filter_map(|r| serde_json::from_value(r).ok()).collect();
    let (raw, packed) = (file_name(core), packed_file_name(core));
    // The launched file of a game of several files: a Continue another of its files was played from never comes here.
    let launched = launched_file(rom_file);
    let mut others: Vec<String> = Vec::new();
    let mut ours: Vec<((bool, u64, u64, u64), ServerState)> = Vec::new();
    let mut candidate_ids: Vec<u64> = Vec::new();
    let mut foreign_states = 0usize;

    for r in &rows {
        if r.missing_from_fs == Some(true) || r.file_size_bytes == Some(0) {
            continue;
        }
        let packed_match = match r.file_name.as_deref() {
            Some(n) if n.eq_ignore_ascii_case(&raw) => Some(false),
            Some(n) if n.eq_ignore_ascii_case(&packed) => Some(true),
            _ => None,
        };
        if r.matches_core(core) {
            if launched.zip(r.file_id()).is_some_and(|(here, its)| here != its) {
                continue;
            }
            if let (Some(is_packed), Some(md5), Some(save), Some(size)) = (
                packed_match,
                r.label(STATE_MD5).filter(|m| is_md5(m)).map(str::to_ascii_lowercase),
                r.label(SAVE_MD5).filter(|m| *m == NO_SAVE || is_md5(m)).map(str::to_ascii_lowercase),
                r.file_size_bytes.filter(|s| *s > 0),
            ) {
                let updated = r.updated_at.as_deref().and_then(romm_saves::parse_time).unwrap_or(0);
                let labelled = r.label(PLAYED).and_then(romm_saves::parse_time);
                let played = labelled.unwrap_or(updated);
                candidate_ids.push(r.id);
                ours.push((
                    (labelled.is_some(), played, updated, r.id),
                    ServerState { id: r.id, size, played, md5, save, packed: is_packed },
                ));
                continue;
            }
        }
    }

    // RomM 5.5+ save channels: the states in the chosen `default` channel's current snapshot (its state bank) are other
    // programs' (RomM's player in the browser, RetroArch on another device: a Pocket's Continue goes up through
    // `/api/states` with its labels, never into a bank). They are moments of other builds of a core, often in
    // RetroArch's container, which pocket-core's core refuses: a start that took one would say "Continue from RomM" and
    // then start fresh, its own Continue pushed to Previous quit. So none is ever taken. They are counted, and the start
    // says Only pocket-ui Continue states sync here (another core's: which core).
    let mut snap_ids: Vec<u64> = Vec::new();
    // RomM couldn't be asked for the bank: the Continue waits for the next sync, never "up to date" without it.
    if let Some(snap) = romm_saves::channel_snapshot_states(ctx.net, ctx.server, ctx.token, rom_id, rom_file)? {
        foreign_states += snap.other_channel_states;
        for st in &snap.states {
            let row = rows.iter().find(|r| r.id == st.id);
            if row.is_some_and(|r| r.missing_from_fs == Some(true)) {
                continue;
            }
            snap_ids.push(st.id);
            match bank_state_fits(st, row, core) {
                BankFit::Other(canon) => {
                    ours.retain(|(_, s)| s.id != st.id);
                    candidate_ids.retain(|&id| id != st.id);
                    others.push(canon);
                }
                BankFit::Conflict => {
                    ours.retain(|(_, s)| s.id != st.id);
                    candidate_ids.retain(|&id| id != st.id);
                    foreign_states += 1;
                }
                // A pocket-ui Continue row with its own labels is taken from `/api/states` above.
                BankFit::Ours if candidate_ids.contains(&st.id) => {}
                BankFit::Ours => foreign_states += 1,
            }
        }
    }

    for r in &rows {
        if r.missing_from_fs == Some(true) || r.file_size_bytes == Some(0) {
            continue;
        }
        if candidate_ids.contains(&r.id) || snap_ids.contains(&r.id) {
            continue;
        }
        if let Some(other) = r.named_other_core(core) {
            others.push(other);
        } else {
            foreign_states += 1;
        }
    }

    others.sort();
    others.dedup();
    // One that says when it was played goes before any that doesn't (RomM's time of one without says nothing about play);
    // among those without, RomM's time decides.
    ours.sort_by_key(|(key, _)| std::cmp::Reverse(*key));
    let mut seen: Vec<(u64, String)> = Vec::new();
    let mut candidates = Vec::with_capacity(ours.len());
    for (_, s) in ours {
        if !seen.iter().any(|(id, m)| *id == s.id && *m == s.md5) {
            seen.push((s.id, s.md5.clone()));
            candidates.push(s);
        }
    }
    Ok(ServerStates { candidates, others, foreign_states })
}

/// RomM's id of the launched file of a game of several files (`RomFileHint::file_id`, set only for those), if known.
fn launched_file(rom_file: Option<&romm_saves::RomFileHint>) -> Option<u64> {
    rom_file.and_then(|h| h.file_id).filter(|&id| id > 0)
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
    send_pending_for(ctx, rom_id, None, moments, save, save_on_romm)
}

/// Like [`send_pending`], from the launched file `rom_file`: a Continue of a game of several files names it
/// ([`FILE_ID`]), so a start of another of its files never takes it.
pub fn send_pending_for(
    ctx: &Ctx,
    rom_id: u64,
    rom_file: Option<&romm_saves::RomFileHint>,
    moments: &dyn Fn(&str) -> Option<Moments>,
    save: &str,
    save_on_romm: bool,
) -> Up {
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let began = epoch(ctx.data_dir);
    let Some(p) = Book::load(ctx.data_dir).games.get(&rom_id).and_then(|g| g.pending.clone()) else { return Up::Nothing };
    if !(ctx.wanted)() {
        return Up::Nothing;
    }
    // Sync Continue states is off, or went off since the moment was kept: the moment stays here, and nothing waits (the
    // save's retries don't run for it). Asked again before every request; Off and On again since this sync began ends it
    // too.
    let switched_off = || {
        if may_send(ctx, p.time) && epoch(ctx.data_dir) == began {
            return false;
        }
        update_book(ctx.data_dir, |b| {
            if let Some(g) = b.games.get_mut(&rom_id) {
                g.pending = None;
            }
        });
        true
    };
    if switched_off() {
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
    // Read from one open handle, no more than a Continue that syncs (it may have grown since its size was looked at).
    let bytes = match read_at_most(&auto, MAX_STATE) {
        Ok(Some(b)) => b,
        Ok(None) => return drop("the Continue changed since".into()),
        Err(e) => return drop(e.to_string()),
    };
    // Never a damaged moment: the file's own checksum first, then the size of the moment in it before it is unpacked.
    match whole(&bytes) {
        None => return drop("the Continue doesn't read back".into()),
        Some(raw) if raw > MAX_STATE => return drop(format!("a moment of {raw} bytes, more than a Continue that syncs")),
        Some(_) => {}
    }
    // What goes up is the moment as the core wrote it, unpacked whole and checked by its own checksums.
    let Some(raw) = moment_of(&bytes) else { return drop("the Continue doesn't read back".into()) };
    std::mem::drop(bytes);
    let md5 = crate::md5::hex(&raw);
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
    if std::fs::create_dir_all(&dir).is_err() || crate::fsutil::write_atomic(&file, &raw).is_err() {
        return Up::Waiting(Failure::CantWrite);
    }
    // Named for pocket-core, never for the core (whose name RomM's player in the browser would load it with): the core is
    // in the file name.
    let runner = crate::romm::encode_segment(ROMM_RUNNER);
    let url = api(ctx.server, &format!("/api/states?rom_id={rom_id}&emulator={runner}&core={runner}"));
    // The moment is in the work file now: its memory goes before the upload.
    std::mem::drop(raw);
    if switched_off() {
        let _ = std::fs::remove_file(&file);
        return Up::Nothing;
    }
    let a = ctx.net.upload(&url, ctx.token, "stateFile", &file_name(&p.core), &file);
    let _ = std::fs::remove_file(&file);
    // Switched off while it went up: not even its labels follow (without them no Pocket takes it).
    if switched_off() {
        return Up::Nothing;
    }
    // A RomM without states (older than them, or the game gone there): asking again after every game changes nothing.
    if older_romm(a.status) {
        update_book(ctx.data_dir, |b| b.no_states_at = now_secs());
        return drop(format!("RomM takes no states here ({})", a.status));
    }
    if let Some(f) = a.failure() {
        return Up::Waiting(f);
    }
    let Ok(row) = serde_json::from_slice::<StateJson>(&a.body) else { return Up::Waiting(Failure::NotRomm) };
    // The labels after the bytes: until they are there, the MD5 of the last upload doesn't match and no Pocket takes it.
    let mut labels: Vec<String> = row.labels.iter().flatten().flatten().filter(|l| !l.starts_with("pocket-ui ")).cloned().collect();
    labels.push(format!("{PLAYED}{}", romm_saves::iso_utc(p.time)));
    labels.push(format!("{STATE_MD5}{md5}"));
    labels.push(format!("{SAVE_MD5}{save}"));
    if let Some(id) = launched_file(rom_file) {
        labels.push(format!("{FILE_ID}{id}"));
    }
    let body = serde_json::json!({ "labels": labels }).to_string();
    // The last word before the labels make it a Continue other Pockets take.
    if switched_off() {
        return Up::Nothing;
    }
    let put = ctx.net.call("PUT", &api(ctx.server, &format!("/api/states/{}/labels", row.id)), Some(ctx.token), Some(&body));
    // A RomM whose states take no labels: no Pocket would ever take this Continue, so it isn't sent again either.
    if older_romm(put.status) {
        update_book(ctx.data_dir, |b| b.no_states_at = now_secs());
        return drop(format!("RomM keeps no labels on states ({})", put.status));
    }
    if let Some(f) = put.failure() {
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
    /// Sync Continue states is off (`settings::romm_states`).
    Off,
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

/// Result of a Continue pull check, carrying both the transfer outcome and how many unmanaged/foreign states exist on RomM.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct DownReport {
    pub down: Down,
    pub foreign_states: usize,
}

/// Whether the maker of the Continue here is `core` on pocket-core, as far as the marks say. `recents`: the mark the
/// recent games keep (`frozen::Game::mark`). `ours`: the Continue here is the very one this Pocket sent or took for
/// `core`. Any other Continue without a mark is nobody's for sure.
fn maker_is(core: &str, m: &Moments, recents: Option<&Mark>, has_moment: bool, ours: bool) -> bool {
    if !has_moment {
        return true;
    }
    let same = |mark: &Mark| mark.emulator == EMULATOR && mark.core == core;
    let beside = m.mark_beside.then(|| crate::frozen_phone::read_mark(&m.base)).flatten();
    if beside.as_ref().is_some_and(|b| !same(b)) || recents.is_some_and(|r| !same(r)) {
        return false;
    }
    ours || beside.is_some() || recents.is_some()
}

/// Before game `rom_id` starts with `core` on pocket-core: RomM's Continue of that core comes when it is newer play
/// than the one here and goes with the in-game save here (`save`, [`save_word`]); the one here becomes Previous quit.
/// `stop`: the start stopped waiting (the download keeps what it has for next time).
pub fn before_start(ctx: &Ctx, rom_id: u64, core: &str, m: &Moments, recents: Option<&Mark>, save: &str, stop: &AtomicBool) -> Down {
    before_start_report(ctx, rom_id, None, core, m, recents, save, stop).down
}

/// Like [`before_start`], also bound to `rom_file` for RomM 5.5+ save channel selection and returning how many
/// unmanaged/foreign states exist on RomM for honest UI feedback.
#[allow(clippy::too_many_arguments)]
pub fn before_start_report(
    ctx: &Ctx,
    rom_id: u64,
    rom_file: Option<&romm_saves::RomFileHint>,
    core: &str,
    m: &Moments,
    recents: Option<&Mark>,
    save: &str,
    stop: &AtomicBool,
) -> DownReport {
    let plain = |down: Down| DownReport { down, foreign_states: 0 };
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let began = epoch(ctx.data_dir);
    if !valid_core(core) {
        return plain(Down::Skipped(Skip::NotHere));
    }
    if !(ctx.wanted)() {
        return plain(Down::Same);
    }
    if !still_allowed(ctx, began) {
        return plain(Down::Skipped(Skip::Off));
    }
    let Some(ticket) = ctx.gate.ticket() else { return plain(Down::Late) };
    let auto = m.auto();
    let here = stamp(&auto);
    if m.busy() {
        return plain(Down::Skipped(Skip::InUse));
    }
    let local = here.and_then(|(size, _)| Here::of(&auto, size));
    let agreed = Book::load(ctx.data_dir).games.get(&rom_id).and_then(|g| g.agreed.get(core).cloned());
    let ours = local.as_ref().zip(agreed.as_deref()).is_some_and(|(l, a)| l.is(a));
    if !maker_is(core, m, recents, here.is_some(), ours) {
        return plain(Down::Skipped(Skip::OtherMaker));
    }
    if !still_allowed(ctx, began) {
        return plain(Down::Skipped(Skip::Off));
    }
    let found = match server_states(ctx, rom_id, rom_file, core) {
        Ok(found) => found,
        Err(f) => return plain(Down::Waiting(f)),
    };
    let foreign_states = found.foreign_states;
    // Why the ones that didn't fit didn't come (the first of them).
    let mut passed: Option<Down> = None;
    for s in found.candidates {
        if local.as_ref().is_some_and(|l| l.is(&s.md5)) {
            if agreed.as_deref() != Some(s.md5.as_str()) {
                update_book(ctx.data_dir, |b| {
                    b.games.entry(rom_id).or_default().agreed.insert(core.to_string(), s.md5.clone());
                });
            }
            return DownReport { down: Down::Same, foreign_states };
        }
        // RomM's is one this Pocket sent or took already: the one here is later play (and later than any after it).
        if agreed.as_deref() == Some(s.md5.as_str()) {
            return DownReport { down: Down::Skipped(Skip::NotNewer), foreign_states };
        }
        if here.is_some_and(|(_, t)| romm_saves::ours_newer(t, s.played)) {
            return DownReport { down: Down::Skipped(Skip::NotNewer), foreign_states };
        }
        if s.save != save {
            passed.get_or_insert(Down::Skipped(Skip::OtherSave));
            continue;
        }
        if s.size > MAX_STATE {
            passed.get_or_insert(Down::Skipped(Skip::TooBig));
            continue;
        }
        if !still_allowed(ctx, began) {
            return DownReport { down: Down::Skipped(Skip::Off), foreign_states };
        }
        match download(ctx, &s, stop) {
            Ok(bytes) => return DownReport { down: take(ctx, rom_id, core, m, ticket, here, &s, bytes, began), foreign_states },
            // Not whole, not what its labels say, or gone from RomM since the list was read: the next one may be.
            Err(d @ Down::Waiting(Failure::WrongSize | Failure::Gone)) => {
                passed.get_or_insert(d);
            }
            Err(d) => return DownReport { down: d, foreign_states },
        }
    }
    DownReport {
        down: passed.unwrap_or(Down::Skipped(Skip::NoneForCore { others: found.others })),
        foreign_states,
    }
}

/// RomM's Continue `s` (its bytes, checked whole) goes in place of the one here (`here`, as the sync found it).
#[allow(clippy::too_many_arguments)]
fn take(ctx: &Ctx, rom_id: u64, core: &str, m: &Moments, ticket: u64, here: Option<(u64, u64)>, s: &ServerState, bytes: Vec<u8>, began: u64) -> Down {
    let auto = m.auto();
    // The moment as the core wrote it is packed as the card keeps a Continue (`state_file`), and must unpack to the very
    // bytes RomM had; a 0.10 or 0.11 Pocket's is that file already (unpacked whole by `download`).
    let bytes = if s.packed {
        bytes
    } else {
        match crate::state_file::pack(&bytes) {
            Ok(file) if crate::state_file::unpack_packed(&file).is_ok_and(|raw| raw == bytes) => file,
            Ok(_) => return Down::Failed("the Continue didn't pack as it came".into()),
            Err(e) => return Down::Failed(e.to_string()),
        }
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
    std::mem::drop(bytes);
    // The one here is kept aside for Previous quit before the gate (a second name; a copy on a card without links). When
    // it can't be kept, it stays the Continue: this Pocket's own play is never replaced without it.
    let mut prev = match crate::slots::prepare_prev_kept(&auto) {
        Ok(plan) => plan,
        Err(e) => {
            let _ = std::fs::remove_file(&staged);
            return Down::Failed(format!("the Continue here couldn't be kept as Previous quit: {e}"));
        }
    };
    let put = romm_saves::gate_write(ctx.gate, ticket, || {
        // Still the Continue the sync decided on, still wanted by the sync that began it.
        if !still_allowed(ctx, began) || stamp(&auto) != here || m.busy() {
            return Err(None);
        }
        install(&auto, &staged, &m.base, mark.as_ref(), prev.take()).map_err(Some)
    });
    if let Some(plan) = prev {
        crate::slots::abort_prev(plan);
    }
    let _ = std::fs::remove_file(&staged);
    match put {
        None | Some(Err(None)) if !crate::settings::romm_states(ctx.data_dir) || epoch(ctx.data_dir) != began => Down::Skipped(Skip::Off),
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
            Fetched::Unanswered(why) => return Err(Down::Waiting(why)),
            Fetched::NoSpace | Fetched::CantWrite => return Err(Down::Failed("the Continue couldn't be written to the card".into())),
            Fetched::Broke => return Err(Down::Waiting(Failure::Broke)),
        }
    }
    // Read from one open handle, no more than RomM said (which is at most a Continue that syncs).
    let bytes = match read_at_most(&part, s.size) {
        Ok(Some(b)) if b.len() as u64 == s.size => b,
        Ok(_) => Vec::new(),
        Err(e) => return Err(Down::Failed(e.to_string())),
    };
    let _ = std::fs::remove_file(&part);
    // The size and MD5 RomM's labels give; a 0.10 or 0.11 Pocket's is unpacked whole before it is taken (pocket-ui's
    // format, both its checksums, a moment no bigger than [`MAX_STATE`]); a moment as the core wrote it has a size a
    // Continue that syncs can hold.
    let fits = if s.packed { moment_of(&bytes).is_some() } else { !bytes.is_empty() && bytes.len() as u64 <= MAX_STATE };
    if crate::md5::hex(&bytes) != s.md5 || !fits {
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

/// Puts the staged Continue in place by one rename over the one here, which `prev` (`slots::prepare_prev_kept`) set aside
/// under a second name first and which becomes Previous quit only once the new one is there, with its picture, as a Quit
/// makes it. The mark (when kept beside) goes first. Should the rename fail, the mark is put back and what was set aside
/// goes: the Continue and Previous quit stay as they were. At no point is there no Continue here. Only renames: quick
/// under the gate.
fn install(auto: &Path, staged: &Path, base: &Path, mark: Option<&Mark>, prev: Option<crate::slots::PrevPlan>) -> std::io::Result<()> {
    let mark_file = crate::frozen_phone::mark_path(base);
    let old_mark = mark.map(|_| std::fs::read(&mark_file).ok());
    if let Some(mark) = mark {
        crate::frozen_phone::write_mark(base, mark);
    }
    if let Err(e) = std::fs::rename(staged, auto) {
        match old_mark {
            Some(Some(bytes)) => {
                let _ = crate::fsutil::write_atomic(&mark_file, &bytes);
            }
            Some(None) => {
                let _ = std::fs::remove_file(&mark_file);
            }
            None => {}
        }
        if let Some(plan) = prev {
            crate::slots::abort_prev(plan);
        }
        return Err(e);
    }
    // Nothing set aside (no Continue here, or no room for its copy): a Previous quit of an older moment stays.
    if let Some(plan) = prev {
        crate::slots::commit_prev(auto, plan);
    }
    // A picture of an older moment isn't this one's.
    let _ = std::fs::remove_file(crate::slots::preview_path(auto));
    if let Some(d) = auto.parent() {
        sync_dir(d)?;
    }
    Ok(())
}

#[cfg(test)]
#[path = "romm_states_tests.rs"]
mod tests;
