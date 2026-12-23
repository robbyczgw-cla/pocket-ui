//! Moving from another card (`Settings › Games › Move from another card`): what an SD card from another handheld holds,
//! told by its folders alone, and a copy of it into this handheld's own places that never replaces anything.
//!
//! * [`plan`] opens and identifies the source and destination roots, walks every descendant via handle-relative
//!   `O_NOFOLLOW` calls, groups SRAM+RTC pairs and PSP `SAVEDATA/<ID>` slots as atomic units, checks cluster-rounded
//!   space and filesystem limits, and reports what would happen without writing anything.
//! * [`apply`] re-verifies every root mount identity and live free space before writing, copies games before dependent
//!   saves and covers, stages and read-back verifies saves and BIOS files with `POSIX_FADV_DONTNEED`, publishes via
//!   handle-bound `RENAME_NOREPLACE`, syncs newly created directory chains, and maintains a durable progress receipt.
//! * [`undo`] validates the receipt inside `<data>/card-imports/`, binds every target to authorized roots in [`Target`],
//!   verifies `(dev, ino, size, mtime, ctime)` plus SHA-256 and CRC-32 on open handles under a shared lock, and moves
//!   undone saves into a recoverable quarantine before unlinking.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};

use sha2::Digest;

use crate::card_save_import::{
    self, copy_psp_savedir_in_dir, copy_save_pair_in_dir, copy_single_file_in_dir,
    edge_sha256_open_file, hash_open_file, hash_open_file_cancellable, hex_lower,
    psp_dirs_identical, recover_all_pair_journals_in_dir, same_open_files,
    same_open_files_cancellable, sibling_save_names, CompareOutcome, FileCopyOutcome,
    PairCopyOutcome, PspDirCopyOutcome, PublishedFile, ShelfGame, DIGEST_CACHE_MIN_BYTES,
};
use crate::fsutil::dirfd::{
    is_plain_relative, round_to_cluster, sync_dirs_checked, DirFd, EntryKind, FileId, FsSpace,
    MountIdentity, PublishNoReplace,
};
use crate::library_names::SysInfo;

/// Room left free on every file system after a copy, so saves can still be written while playing.
pub const ROOM_TO_SPARE: u64 = 64 << 20;
/// The largest BIOS or system file copied (a firmware folder holds a few MB per file).
const MAX_BIOS_BYTES: u64 = 512 << 20;
/// Pictures larger than this are no cover (`gamelist` reads at most 1 MB as well).
const MAX_COVER_BYTES: u64 = 4 << 20;
/// Maximum receipt JSON size accepted by [`undo`].
const MAX_RECEIPT_BYTES: u64 = 32 << 20;
/// How deep the folders of one system are read (a disc game in its own folder, a few sorting folders).
const MAX_GAME_DEPTH: usize = 3;
/// How deep a folder of games that pocket-core starts as folders is copied (`hostsys::folders_are_games`).
const MAX_TREE_DEPTH: usize = 8;
/// How deep a BIOS folder is read (`bios/dc/`, `bios/np2kai/`).
const MAX_BIOS_DEPTH: usize = 3;
/// File types of saves kept beside a game.
const SAVE_EXTS: &[&str] = &["srm", "sav", "rtc", "dsv", "mcr"];
/// Folders inside a system's folder that hold no games: pictures, manuals, saves, states.
const NOT_GAME_DIRS: &[&str] = &[
    "imgs", "images", "media", "covers", "boxart", "box", "box2d", "boxes", "3dboxes", "snaps", "snap", "screenshots",
    "titles", "titlescreens", "thumbnails", "marquees", "wheels", "logos", "videos", "manuals", "saves", "states",
    "savestates", "backup", "backups", "sync-backups",
];
/// Folders at the top of a card that are never a system: the card's own places and launcher scripts.
const NOT_SYSTEM_DIRS: &[&str] = &["roms", "bios", "saves", "media", "imgs", "ports", "apps", "tools", "system", "themes"];

/// What a file is to the player.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Kind {
    Game,
    Save,
    Bios,
    Cover,
}

impl Kind {
    fn word(self) -> &'static str {
        match self {
            Kind::Game => "game",
            Kind::Save => "save",
            Kind::Bios => "bios",
            Kind::Cover => "cover",
        }
    }

    fn from_word(w: &str) -> Option<Kind> {
        Some(match w {
            "game" => Kind::Game,
            "save" => Kind::Save,
            "bios" => Kind::Bios,
            "cover" => Kind::Cover,
            _ => return None,
        })
    }

    /// Saves and BIOS files are read back and compared before they are published.
    fn verified(self) -> bool {
        matches!(self, Kind::Save | Kind::Bios)
    }
}

/// Authorized destination root category bound at plan time.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum DstRoot {
    RomsRoot,
    BiosDir,
    DataDir,
    SystemDir(String),
    InPlaceSource,
}

impl DstRoot {
    fn tag(&self) -> String {
        match self {
            DstRoot::RomsRoot => "roms".to_string(),
            DstRoot::BiosDir => "bios".to_string(),
            DstRoot::DataDir => "data".to_string(),
            DstRoot::SystemDir(id) => format!("system:{id}"),
            DstRoot::InPlaceSource => "in_place".to_string(),
        }
    }

    fn from_tag(tag: &str) -> Option<Self> {
        match tag {
            "roms" => Some(DstRoot::RomsRoot),
            "bios" => Some(DstRoot::BiosDir),
            "data" => Some(DstRoot::DataDir),
            "in_place" => Some(DstRoot::InPlaceSource),
            other => other.strip_prefix("system:").filter(|id| !id.is_empty()).map(|id| DstRoot::SystemDir(id.to_string())),
        }
    }
}

/// Explicitly separated operating mode for a scan.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum PlanMode {
    #[default]
    ExternalCard,
    InPlaceCard,
}

/// One file of the other card and where it goes here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Item {
    pub kind: Kind,
    /// This handheld's system id (`gba`); empty for BIOS files.
    pub system: String,
    pub src: PathBuf,
    pub dst: PathBuf,
    pub bytes: u64,
}

/// What one system of the other card holds.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SystemCount {
    pub system: String,
    /// The system's full name on this handheld ("Game Boy Advance").
    pub name: String,
    /// Games to copy.
    pub games: usize,
    /// Games this handheld already reads where they are (the other card is its games card): nothing to copy.
    pub in_place: usize,
    /// Saves to copy beside their games.
    pub saves: usize,
    /// Box art to copy into pocket-ui's covers.
    pub covers: usize,
}

/// Why a plan is not carried out.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refusal {
    /// The other card found nothing a system here takes.
    NothingFound,
    /// The other card is this handheld's own folder (or holds it): it would be copied onto itself.
    SameCard,
    /// Not enough room: `need` bytes (with [`ROOM_TO_SPARE`]) on a file system with `free`.
    NoRoom { need: u64, free: u64 },
    /// Free space could not be queried on a destination file system.
    SpaceUnknown,
    /// A file exceeds the destination file system's maximum file size (for example, 4 GiB - 1 on FAT32).
    FileTooLarge { name: String, bytes: u64, limit: u64 },
    /// The card or a destination root changed after the scan: re-scan before copying.
    CardChanged,
}

/// Where things go on this handheld.
#[derive(Clone, Debug)]
pub struct Target {
    /// The folder of the systems' folders (`/storage/roms`).
    pub roms_root: PathBuf,
    /// The BIOS folder (`hostsys::bios_dir`).
    pub bios_dir: PathBuf,
    /// pocket-ui's data folder: covers (`covers::cover_path`) and receipts.
    pub data_dir: PathBuf,
    /// The systems of this handheld (`library::all_systems`).
    pub catalog: Vec<SysInfo>,
    /// Folders whose system folders this handheld reads where they are (`roms_root`, the games card's top,
    /// `library::other_folders`): a system folder directly in one of them is on the shelf already.
    pub read_in_place: Vec<PathBuf>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct AuthorizedRoot {
    pub full_path: PathBuf,
    pub anchor_path: PathBuf,
    pub anchor_rel: PathBuf,
    pub anchor_id: MountIdentity,
}

impl AuthorizedRoot {
    fn open_verified(&self, no_follow: bool) -> io::Result<DirFd> {
        let anchor = if no_follow {
            DirFd::open_root_no_follow(&self.anchor_path)?
        } else {
            DirFd::open_root_allow_mount(&self.anchor_path)?
        };
        let live_id = anchor.identity()?;
        if !live_id.same_root(&self.anchor_id) {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "root mount identity changed"));
        }
        Ok(anchor)
    }

    fn open_existing_dir(&self, rel: &Path, no_follow: bool) -> io::Result<Option<DirFd>> {
        let anchor = self.open_verified(no_follow)?;
        let combined = join_rel(&self.anchor_rel, rel);
        if combined.as_os_str().is_empty() {
            return Ok(Some(anchor));
        }
        match anchor.open_rel_dir(&combined) {
            Ok(d) => Ok(Some(d)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
        }
    }

    fn ensure_dir(&self, rel: &Path, no_follow: bool) -> io::Result<(DirFd, Vec<DirFd>)> {
        let anchor = self.open_verified(no_follow)?;
        let combined = join_rel(&self.anchor_rel, rel);
        anchor.ensure_rel_dir(&combined)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum GameDepState {
    ToCopy { game_id: u64 },
    Existing { dst_root: DstRoot, dst_rel: PathBuf, src_rel: Option<PathBuf>, expected_id: FileId },
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PlannedFile {
    pub item: Item,
    pub src_rel: PathBuf,
    pub dst_root: DstRoot,
    pub dst_rel: PathBuf,
    pub game_id: Option<u64>,
    pub game_dep: Option<GameDepState>,
    pub siblings: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CopyUnit {
    Single(PlannedFile),
    SavePair {
        sram: PlannedFile,
        rtc: PlannedFile,
        dst_root: DstRoot,
        dst_dir_rel: PathBuf,
        stem: String,
        siblings: Vec<String>,
        game_dep: Option<GameDepState>,
    },
    PspSaveDir {
        save_id: String,
        src_dir_rel: PathBuf,
        dst_root: DstRoot,
        dst_savedata_rel: PathBuf,
        files: Vec<(PathBuf, PlannedFile)>,
    },
}

/// Optional filesystem override used in tests to simulate FAT32 4 GiB limits, 32 KiB clusters, or
/// unknown space deterministically.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct FsLimitsOverride {
    pub block_size: u64,
    pub max_file_size: Option<u64>,
    pub free_override: Option<Option<u64>>,
}

/// What a scan of the other card found and what a copy would do. Nothing is written until [`apply`].
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Plan {
    pub source: PathBuf,
    /// Files to copy, ordered with games before dependent saves and covers.
    pub copy: Vec<Item>,
    /// Files here already with the same content: nothing to do (a second run finds everything here).
    pub same: Vec<Item>,
    /// Games, saves and BIOS files here already with other content (or ambiguous / blocked units): they stay as they are.
    pub conflicts: Vec<Item>,
    /// Box art that pocket-ui has its own picture for already: the own one stays.
    pub covers_kept: usize,
    /// Per system, sorted by name.
    pub systems: Vec<SystemCount>,
    /// BIOS files to copy.
    pub bios: usize,
    /// Logical bytes the copy writes.
    pub need: u64,
    /// Cluster-rounded bytes including new directories, pair journals, and receipt overhead.
    pub disk_need: u64,
    /// The least free room of the file systems written to, before the copy (None when unknown).
    pub free: Option<u64>,
    /// Links on the other card that were left alone.
    pub links_skipped: usize,
    pub refusal: Option<Refusal>,
    pub mode: PlanMode,
    pub(crate) source_id: Option<MountIdentity>,
    pub(crate) roots: BTreeMap<DstRoot, AuthorizedRoot>,
    pub(crate) units: Vec<CopyUnit>,
    pub(crate) writes_to_source_flag: bool,
    pub(crate) fs_override: Option<FsLimitsOverride>,
}

impl Plan {
    pub fn games(&self) -> usize {
        self.systems.iter().map(|s| s.games).sum()
    }

    pub fn in_place(&self) -> usize {
        self.systems.iter().map(|s| s.in_place).sum()
    }

    pub fn saves(&self) -> usize {
        self.systems.iter().map(|s| s.saves).sum()
    }

    pub fn covers(&self) -> usize {
        self.systems.iter().map(|s| s.covers).sum()
    }

    /// Does the copy write onto the other card? Computed from mount identity overlap and in-place
    /// mode rather than a lexical path prefix alone.
    pub fn writes_to_source(&self) -> bool {
        if self.source_id.is_some() {
            self.writes_to_source_flag
        } else {
            self.copy.iter().any(|i| i.dst.starts_with(&self.source))
        }
    }

    /// Different saves here that stay as they are.
    pub fn save_conflicts(&self) -> usize {
        self.conflicts.iter().filter(|i| i.kind == Kind::Save).count()
    }

    /// Anything to copy or anything to say: a card with games read in place says so too.
    pub fn found_anything(&self) -> bool {
        !self.copy.is_empty() || !self.same.is_empty() || !self.conflicts.is_empty() || self.in_place() > 0 || self.covers_kept > 0
    }
}

/// What happened to one file of a copy.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Done {
    Copied { crc: u32 },
    /// Published at destination, but directory durability sync or hardlink temp cleanup failed.
    CopiedUnconfirmed { crc: u32 },
    /// Arrived here meanwhile with the same content.
    Same,
    /// Arrived here meanwhile with other content: left as it is.
    Kept,
    Failed,
}

/// The end of a copy.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Outcome {
    pub copied: usize,
    pub copied_saves: usize,
    /// Files published under their final name whose durability sync or temp cleanup could not be confirmed.
    pub unconfirmed: usize,
    pub same: usize,
    /// Different files here that stayed as they were (the plan's and those that came meanwhile).
    pub kept: usize,
    pub kept_saves: usize,
    pub failed: usize,
    /// Stopped before the end (the card came out, the player left, or space ran out).
    pub stopped: bool,
    /// Stopped because the destination returned ENOSPC / EDQUOT.
    pub out_of_space: bool,
    /// Writing or syncing the durable progress receipt failed.
    pub receipt_failed: bool,
    /// Saves went beside the games of the other card (it is the games card, read in place): it is not untouched.
    pub wrote_to_source: bool,
    pub refusal: Option<Refusal>,
    /// Where the receipt went (None when there was nothing to write down, or it could not be written).
    pub receipt: Option<PathBuf>,
}

impl Outcome {
    /// What the copy did, in short sentences (English; painted translated line by line).
    pub fn sentences(&self) -> Vec<String> {
        let mut out = Vec::new();
        match &self.refusal {
            Some(Refusal::NoRoom { .. }) => out.push(NO_ROOM.to_string()),
            Some(Refusal::SameCard) => out.push(SAME_CARD.to_string()),
            Some(Refusal::NothingFound) => out.push(NOTHING_FOUND.to_string()),
            Some(Refusal::SpaceUnknown) => out.push(SPACE_UNKNOWN.to_string()),
            Some(Refusal::FileTooLarge { .. }) => out.push(FILE_TOO_LARGE.to_string()),
            Some(Refusal::CardChanged) => out.push(CARD_CHANGED.to_string()),
            None => {}
        }
        if self.refusal.is_some() {
            return out;
        }
        out.push(match self.copied {
            0 if self.failed == 0 && self.kept == 0 && self.unconfirmed == 0 => ALL_HERE.to_string(),
            0 => "Nothing was copied.".to_string(),
            1 => "Copied 1 file from the other card.".to_string(),
            n => format!("Copied {n} files from the other card."),
        });
        if self.unconfirmed == 1 {
            out.push("1 copied file could not be confirmed on the card.".to_string());
        } else if self.unconfirmed > 1 {
            out.push(format!("{} copied files could not be confirmed on the card.", self.unconfirmed));
        }
        if self.kept_saves == 1 {
            out.push("1 save here was different and stayed as it was.".to_string());
        } else if self.kept_saves > 1 {
            out.push(format!("{} saves here were different and stayed as they were.", self.kept_saves));
        }
        let other_kept = self.kept.saturating_sub(self.kept_saves);
        if other_kept == 1 {
            out.push("1 file here was different and stayed as it was.".to_string());
        } else if other_kept > 1 {
            out.push(format!("{other_kept} files here were different and stayed as they were."));
        }
        if self.failed == 1 {
            out.push("1 file could not be copied. Check the card and the free space.".to_string());
        } else if self.failed > 1 {
            out.push(format!("{} files could not be copied. Check the card and the free space.", self.failed));
        }
        if self.out_of_space {
            out.push(OUT_OF_SPACE.to_string());
        } else if self.stopped {
            out.push(STOPPED.to_string());
        }
        if self.receipt_failed {
            out.push(RECEIPT_FAILED.to_string());
        }
        if !self.wrote_to_source {
            out.push(UNTOUCHED.to_string());
        }
        out
    }
}

/// The sentences the page and [`Outcome::sentences`] say (English, translated where painted).
pub const NOTHING_FOUND: &str = "No games, saves or BIOS files found on the other card.";
pub const SAME_CARD: &str = "That is this handheld's own games folder. Nothing to move.";
pub const NO_ROOM: &str = "Not enough free space here for everything. Nothing was copied.";
pub const SPACE_UNKNOWN: &str = "Could not check free space here. Nothing was copied.";
pub const FILE_TOO_LARGE: &str = "A file on the other card is too large for this card's file system. Nothing was copied.";
pub const CARD_CHANGED: &str = "The card changed after the scan. Open this page again before copying.";
pub const OUT_OF_SPACE: &str = "Stopped because the card ran out of free space.";
pub const RECEIPT_FAILED: &str = "The import list could not be saved.";
pub const ALL_HERE: &str = "Everything from the other card is here already.";
pub const STOPPED: &str = "Stopped before the end. Open it again to copy the rest.";
pub const UNTOUCHED: &str = "The other card stayed untouched.";

// ---- helpers & root authorization ---------------------------------------------------------------------------------------

fn plain(s: &str) -> String {
    s.chars().filter(|c| c.is_alphanumeric()).flat_map(char::to_lowercase).collect()
}

fn hidden(name: &str) -> bool {
    crate::library::computer_litter(name) || name.starts_with('_')
}

fn ext_of(path: &Path) -> String {
    path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default()
}

fn join_rel(a: &Path, b: &Path) -> PathBuf {
    if a.as_os_str().is_empty() {
        b.to_path_buf()
    } else if b.as_os_str().is_empty() {
        a.to_path_buf()
    } else {
        a.join(b)
    }
}

fn authorize_root(path: &Path, no_follow_existing: bool) -> Option<AuthorizedRoot> {
    if let Ok(fd) = if no_follow_existing { DirFd::open_root_no_follow(path) } else { DirFd::open_root_allow_mount(path) } {
        let id = fd.identity().ok()?;
        return Some(AuthorizedRoot {
            full_path: path.to_path_buf(),
            anchor_path: path.to_path_buf(),
            anchor_rel: PathBuf::new(),
            anchor_id: id,
        });
    }
    // Root does not exist yet: anchor at nearest existing ancestor and verify only plain relative
    // components beneath it (so no symlink exists along the missing suffix).
    let mut cur = path;
    let mut tail: Vec<OsString> = Vec::new();
    while let Some(parent) = cur.parent() {
        let Some(name) = cur.file_name() else { return None };
        tail.push(name.to_os_string());
        if let Ok(fd) = DirFd::open_root_allow_mount(parent) {
            let id = fd.identity().ok()?;
            tail.reverse();
            let mut rel = PathBuf::new();
            for part in tail {
                rel.push(part);
            }
            if !is_plain_relative(&rel) {
                return None;
            }
            return Some(AuthorizedRoot {
                full_path: path.to_path_buf(),
                anchor_path: parent.to_path_buf(),
                anchor_rel: rel,
                anchor_id: id,
            });
        }
        cur = parent;
    }
    None
}

fn authorize_target_roots(target: &Target, source: &Path, source_id: &MountIdentity) -> BTreeMap<DstRoot, AuthorizedRoot> {
    let mut roots = BTreeMap::new();
    if let Some(r) = authorize_root(&target.roms_root, false) {
        roots.insert(DstRoot::RomsRoot, r);
    }
    if let Some(r) = authorize_root(&target.bios_dir, false) {
        roots.insert(DstRoot::BiosDir, r);
    }
    if let Some(r) = authorize_root(&target.data_dir, false) {
        roots.insert(DstRoot::DataDir, r);
    }
    for sys in &target.catalog {
        if sys.path.strip_prefix(&target.roms_root).is_err() {
            if let Some(r) = authorize_root(&sys.path, false) {
                roots.insert(DstRoot::SystemDir(sys.id.clone()), r);
            }
        }
    }
    roots.insert(
        DstRoot::InPlaceSource,
        AuthorizedRoot {
            full_path: source.to_path_buf(),
            anchor_path: source.to_path_buf(),
            anchor_rel: PathBuf::new(),
            anchor_id: source_id.clone(),
        },
    );
    roots
}

fn dst_root_for_system(sys: &SysInfo, target: &Target) -> Option<(DstRoot, PathBuf)> {
    if let Ok(rel) = sys.path.strip_prefix(&target.roms_root) {
        if rel.as_os_str().is_empty() || is_plain_relative(rel) {
            return Some((DstRoot::RomsRoot, rel.to_path_buf()));
        }
    }
    Some((DstRoot::SystemDir(sys.id.clone()), PathBuf::new()))
}

/// Computes the effective mount identity of an authorized root, adjusting paths when anchored at
/// a parent above a not-yet-existing target directory.
fn effective_root_id(root: &AuthorizedRoot) -> MountIdentity {
    if root.anchor_rel.as_os_str().is_empty() {
        return root.anchor_id.clone();
    }
    let mut adjusted = root.anchor_id.clone();
    // An unborn child directory does not share its parent's inode.
    adjusted.ino = 0;
    if let Some(ref mut c) = adjusted.canonical_path {
        *c = c.join(&root.anchor_rel);
    }
    if let Some(ref mut f) = adjusted.fs_rel_path {
        *f = f.join(&root.anchor_rel);
    }
    adjusted
}

/// Pure topology check separating real self-imports (`Refusal::SameCard`) from legitimate
/// in-place second-slot cards (such as ROCKNIX binding `games-external/roms` onto `/storage/roms`).
fn is_own_place_with_ids(
    source_id: &MountIdentity,
    overlapping_own: &[&MountIdentity],
    roms_root_id: Option<&MountIdentity>,
    in_place_ids: &[MountIdentity],
    roms_child_ids: &[MountIdentity],
) -> bool {
    if overlapping_own.is_empty() {
        return false;
    }
    // If `source` itself is equal to or inside `roms_root`, it is always this handheld's own games folder.
    if roms_root_id.is_some_and(|r| r.contains(source_id)) {
        return true;
    }
    // A second-slot card is allowed to overlap `read_in_place` targets when either:
    // (a) its direct non-symlink `roms` child is the exact directory of a `read_in_place` root
    //     (ROCKNIX slot-2 bind-mount: `games-external/roms` bound to `/storage/roms`), or
    // (b) `source` itself is an explicit non-`roms_root` `read_in_place` root (top-level games card).
    let matched_in_place: Vec<&MountIdentity> = in_place_ids
        .iter()
        .filter(|rip| {
            roms_child_ids.iter().any(|child| child.same_dir(rip))
                || (source_id.same_dir(rip) && roms_root_id.is_none_or(|rr| !rip.overlaps(rr)))
        })
        .collect();
    if matched_in_place.is_empty() {
        return true;
    }
    // Every overlapping own path (`roms_root`, `bios_dir`, catalog system dirs) must live inside
    // one of the matched `read_in_place` roots, and `source` must not live inside any own path.
    !overlapping_own
        .iter()
        .all(|own| !own.contains(source_id) && matched_in_place.iter().any(|rip| rip.contains(own)))
}

/// Checks whether `source_id` is or overlaps this handheld's own folders in a way that cannot be
/// served safely as an in-place games card (overlapping `data_dir`, equal to or inside
/// `roms_root`/`bios_dir`/catalog, or an unrelated mount alias).
fn is_own_place(source_fd: &DirFd, source_id: &MountIdentity, target: &Target) -> bool {
    if authorize_root(&target.data_dir, false)
        .is_some_and(|root| source_id.overlaps(&effective_root_id(&root)))
    {
        return true;
    }

    let mut own_ids: Vec<MountIdentity> = Vec::new();
    for p in [&target.roms_root, &target.bios_dir]
        .into_iter()
        .chain(target.catalog.iter().map(|s| &s.path))
    {
        if let Some(root) = authorize_root(p, false) {
            own_ids.push(effective_root_id(&root));
        }
    }

    let overlapping: Vec<&MountIdentity> = own_ids.iter().filter(|own| source_id.overlaps(own)).collect();
    if overlapping.is_empty() {
        return false;
    }

    let roms_root_id = authorize_root(&target.roms_root, false).map(|r| effective_root_id(&r));
    let in_place_ids: Vec<MountIdentity> = target
        .read_in_place
        .iter()
        .filter_map(|p| authorize_root(p, false).map(|r| effective_root_id(&r)))
        .collect();
    let roms_child_ids: Vec<MountIdentity> = child_dirs_ci_fd(source_fd, "roms")
        .into_iter()
        .filter_map(|(_, fd)| fd.identity().ok())
        .collect();

    is_own_place_with_ids(source_id, &overlapping, roms_root_id.as_ref(), &in_place_ids, &roms_child_ids)
}

fn dir_dev_ino(dir: &DirFd) -> Option<(u64, u64)> {
    dir.stat().ok().map(|st| (st.st_dev as u64, st.st_ino as u64))
}

fn listing_fd(dir: &DirFd, links: &mut usize) -> (Vec<OsString>, Vec<(OsString, u64)>) {
    let (mut dirs, mut files) = (Vec::new(), Vec::new());
    let Ok(entries) = dir.read_entries() else { return (dirs, files) };
    for entry in entries {
        let Some(name) = entry.name.to_str() else { continue };
        if hidden(name) {
            continue;
        }
        match entry.kind {
            EntryKind::Symlink => *links += 1,
            EntryKind::Dir => dirs.push(entry.name),
            EntryKind::File => files.push((entry.name, entry.size)),
            EntryKind::Other => {}
        }
    }
    (dirs, files)
}

fn child_dirs_ci_fd(dir: &DirFd, target_name: &str) -> Vec<(OsString, DirFd)> {
    let Ok(entries) = dir.read_entries() else { return Vec::new() };
    let mut out = Vec::new();
    for entry in entries {
        if entry.kind != EntryKind::Dir {
            continue;
        }
        if entry.name.to_str().is_some_and(|n| n.eq_ignore_ascii_case(target_name)) {
            if let Ok(sub) = dir.open_subdir(&entry.name) {
                out.push((entry.name, sub));
            }
        }
    }
    out
}

/// A game found on the other card.
struct FoundGame {
    id: u64,
    system: String,
    src: PathBuf,
    src_rel: PathBuf,
    src_file_id: FileId,
    dst: PathBuf,
    dst_root: DstRoot,
    dst_rel: PathBuf,
    bytes: u64,
}

/// A save file found beside a game on the other card.
struct BesideSave {
    src: PathBuf,
    src_rel: PathBuf,
    bytes: u64,
}

/// A system folder of the other card: its system here and whether it is read where it is.
struct SystemDir {
    sys: SysInfo,
    dir: PathBuf,
    rel: PathBuf,
    in_place: bool,
    dst_root: DstRoot,
    dst_base_rel: PathBuf,
}

fn system_parents_fd(source_fd: &DirFd) -> Vec<(PathBuf, DirFd)> {
    let mut out = Vec::new();
    for (name, fd) in child_dirs_ci_fd(source_fd, "roms") {
        out.push((PathBuf::from(name), fd));
    }
    if let Ok(top) = source_fd.try_clone() {
        out.push((PathBuf::new(), top));
    }
    out
}

fn read_in_place_fd(dir_fd: &DirFd, parent_fd: &DirFd, own_ids: &[MountIdentity], in_place_ids: &[MountIdentity]) -> bool {
    let dir_id = dir_fd.identity().ok();
    let parent_id = parent_fd.identity().ok();
    dir_id.as_ref().is_some_and(|id| own_ids.iter().any(|o| o.same_dir(id)))
        || parent_id.as_ref().is_some_and(|id| in_place_ids.iter().any(|r| r.same_dir(id)))
}

fn system_dirs_fd(source: &Path, source_fd: &DirFd, target: &Target, links: &mut usize) -> Vec<SystemDir> {
    let own_ids: Vec<MountIdentity> = target
        .catalog
        .iter()
        .filter_map(|s| DirFd::open_root_allow_mount(&s.path).ok().and_then(|d| d.identity().ok()))
        .collect();
    let in_place_ids: Vec<MountIdentity> = target
        .read_in_place
        .iter()
        .filter_map(|p| DirFd::open_root_allow_mount(p).ok().and_then(|d| d.identity().ok()))
        .collect();
    let mut seen: HashSet<(u64, u64)> = HashSet::new();
    let mut out = Vec::new();
    for (parent_rel, parent_fd) in system_parents_fd(source_fd) {
        let at_top = parent_rel.as_os_str().is_empty();
        let (dirs, _) = listing_fd(&parent_fd, links);
        for dname in dirs {
            let Some(name) = dname.to_str() else { continue };
            if NOT_SYSTEM_DIRS.iter().any(|n| name.eq_ignore_ascii_case(n)) || (at_top && plain(name) == "roms") {
                continue;
            }
            let Some(sys) = crate::library::system_for_folder(name, &target.catalog) else { continue };
            if sys.id == "ports" {
                continue;
            }
            let Ok(sub_fd) = parent_fd.open_subdir(&dname) else { continue };
            if let Some(id) = dir_dev_ino(&sub_fd) {
                if !seen.insert(id) {
                    continue;
                }
            }
            let in_place = read_in_place_fd(&sub_fd, &parent_fd, &own_ids, &in_place_ids);
            let rel = join_rel(&parent_rel, Path::new(&dname));
            let (dst_root, dst_base_rel) = if in_place {
                (DstRoot::InPlaceSource, rel.clone())
            } else {
                let Some(pair) = dst_root_for_system(sys, target) else { continue };
                pair
            };
            out.push(SystemDir {
                sys: sys.clone(),
                dir: source.join(&rel),
                rel,
                in_place,
                dst_root,
                dst_base_rel,
            });
        }
    }
    out
}

fn games_in_fd(
    source: &Path,
    source_fd: &DirFd,
    sd: &SystemDir,
    next_game_id: &mut u64,
    links: &mut usize,
    games: &mut Vec<FoundGame>,
    beside: &mut Vec<BesideSave>,
) {
    let Ok(sd_fd) = source_fd.open_rel_dir(&sd.rel) else { return };
    let exts: HashSet<&str> = sd.sys.extensions.iter().map(String::as_str).collect();
    let tree = crate::hostsys::folders_are_games(&sd.sys.id);
    let mut stack: Vec<(PathBuf, DirFd, usize)> = vec![(PathBuf::new(), sd_fd, 0)];
    while let Some((sub_rel, dir_fd, depth)) = stack.pop() {
        let (dirs, files) = listing_fd(&dir_fd, links);
        for (fname, bytes) in files {
            let file_sub_rel = join_rel(&sub_rel, Path::new(&fname));
            if !is_plain_relative(&file_sub_rel) {
                continue;
            }
            let src_rel = join_rel(&sd.rel, &file_sub_rel);
            let src = source.join(&src_rel);
            let ext = ext_of(&src);
            if SAVE_EXTS.contains(&ext.as_str()) {
                beside.push(BesideSave { src, src_rel, bytes });
                continue;
            }
            let whole = tree && depth >= 1;
            if !(whole || exts.contains(ext.as_str())) || bytes == 0 {
                continue;
            }
            let Ok((_, src_file_id)) = dir_fd.open_file_read(&fname) else { continue };
            let dst_rel = join_rel(&sd.dst_base_rel, &file_sub_rel);
            let dst = if sd.in_place { src.clone() } else { sd.sys.path.join(&file_sub_rel) };
            let id = *next_game_id;
            *next_game_id += 1;
            games.push(FoundGame {
                id,
                system: sd.sys.id.clone(),
                src,
                src_rel,
                src_file_id,
                dst,
                dst_root: sd.dst_root.clone(),
                dst_rel,
                bytes,
            });
        }
        let limit = if tree { MAX_TREE_DEPTH } else { MAX_GAME_DEPTH };
        if depth < limit {
            for dname in dirs.into_iter().rev() {
                let name = dname.to_str().unwrap_or_default();
                if NOT_GAME_DIRS.iter().any(|n| name.eq_ignore_ascii_case(n)) {
                    continue;
                }
                if let Ok(child_fd) = dir_fd.open_subdir(&dname) {
                    stack.push((join_rel(&sub_rel, Path::new(&dname)), child_fd, depth + 1));
                }
            }
        }
    }
}

/// File types that list the other files of one game (a disc's tracks, a game's discs).
const LISTS: &[&str] = &["cue", "m3u", "gdi", "ccd", "toc"];

fn game_count(system: &str, root: &Path, files: &[&FoundGame]) -> usize {
    if !crate::hostsys::folders_are_games(system) {
        let mut by_dir: HashMap<&Path, (usize, usize)> = HashMap::new();
        for f in files {
            let e = by_dir.entry(f.src.parent().unwrap_or(root)).or_default();
            e.0 += 1;
            if LISTS.contains(&ext_of(&f.src).as_str()) {
                e.1 += 1;
            }
        }
        return by_dir.values().map(|&(all, lists)| if lists > 0 { lists } else { all }).sum();
    }
    files
        .iter()
        .filter_map(|f| f.src.strip_prefix(root).ok().and_then(|r| r.components().next()).map(|c| c.as_os_str().to_owned()))
        .collect::<HashSet<_>>()
        .len()
}

fn bios_dirs_fd(source_fd: &DirFd) -> Vec<(PathBuf, DirFd)> {
    let mut seen = HashSet::new();
    let mut out = Vec::new();
    for (parent_rel, parent_fd) in system_parents_fd(source_fd) {
        for (name, fd) in child_dirs_ci_fd(&parent_fd, "bios") {
            if dir_dev_ino(&fd).is_none_or(|id| seen.insert(id)) {
                out.push((join_rel(&parent_rel, Path::new(&name)), fd));
            }
        }
    }
    out
}

fn bios_files_fd(source: &Path, dir_rel: &Path, dir_fd: &DirFd, links: &mut usize) -> Vec<(PathBuf, PathBuf, PathBuf, u64)> {
    let mut out = Vec::new();
    let Ok(root_clone) = dir_fd.try_clone() else { return out };
    let mut stack = vec![(PathBuf::new(), root_clone, 0usize)];
    while let Some((sub_rel, cur_fd, depth)) = stack.pop() {
        let (dirs, files) = listing_fd(&cur_fd, links);
        for (fname, bytes) in files {
            if bytes == 0 || bytes > MAX_BIOS_BYTES {
                continue;
            }
            let rel_in_bios = join_rel(&sub_rel, Path::new(&fname));
            if !is_plain_relative(&rel_in_bios) {
                continue;
            }
            let src_rel = join_rel(dir_rel, &rel_in_bios);
            let dst_rel = bios_place(&rel_in_bios);
            if is_plain_relative(&dst_rel) {
                out.push((source.join(&src_rel), src_rel, dst_rel, bytes));
            }
        }
        if depth < MAX_BIOS_DEPTH {
            for dname in dirs.into_iter().rev() {
                if let Ok(sub_fd) = cur_fd.open_subdir(&dname) {
                    stack.push((join_rel(&sub_rel, Path::new(&dname)), sub_fd, depth + 1));
                }
            }
        }
    }
    out
}

pub(crate) fn bios_place(rel: &Path) -> PathBuf {
    let mut parts = rel.components();
    let (Some(first), rest) = (parts.next(), parts.as_path()) else { return rel.to_path_buf() };
    if rest.as_os_str().is_empty() {
        return rel.to_path_buf();
    }
    let folder = first.as_os_str().to_str().unwrap_or_default();
    let ids = crate::layouts::system_ids(folder);
    if folder.eq_ignore_ascii_case("dc") || ids.iter().any(|id| matches!(*id, "dreamcast" | "naomi" | "atomiswave")) {
        Path::new("dc").join(rest)
    } else if !ids.is_empty() {
        rest.to_path_buf()
    } else {
        rel.to_path_buf()
    }
}

/// Safe `DirFd`-only cover index for one system folder (never follows directory or file symlinks).
struct SafeArtIndex {
    /// lowercase game stem -> (src_rel_under_source, bytes, art_kind)
    by_stem: HashMap<String, (PathBuf, u64, crate::layouts::Kind)>,
}

impl SafeArtIndex {
    fn collect(source_fd: &DirFd, sd: &SystemDir, links: &mut usize) -> Self {
        let mut by_stem: HashMap<String, (PathBuf, u64, crate::layouts::Kind)> = HashMap::new();
        let mut scan_art_parent = |parent_rel: &Path, parent_fd: &DirFd| {
            let Ok(entries) = parent_fd.read_entries() else { return };
            for entry in entries {
                if entry.kind == EntryKind::Symlink {
                    *links += 1;
                    continue;
                }
                if entry.kind != EntryKind::Dir {
                    continue;
                }
                let Some(folder_name) = entry.name.to_str() else { continue };
                let Ok(sub_fd) = parent_fd.open_subdir(&entry.name) else { continue };
                let sub_rel = join_rel(parent_rel, Path::new(&entry.name));
                if folder_name.eq_ignore_ascii_case("media") {
                    if let Ok(inner) = sub_fd.read_entries() {
                        for ie in inner {
                            if ie.kind == EntryKind::Symlink {
                                *links += 1;
                                continue;
                            }
                            if ie.kind != EntryKind::Dir {
                                continue;
                            }
                            let Some(iname) = ie.name.to_str() else { continue };
                            if let Ok(leaf_fd) = sub_fd.open_subdir(&ie.name) {
                                let leaf_rel = join_rel(&sub_rel, Path::new(&ie.name));
                                let kind_folder = if iname.eq_ignore_ascii_case("images") { "covers" } else { iname };
                                Self::scan_leaf(&leaf_rel, &leaf_fd, kind_folder, links, &mut by_stem);
                            }
                        }
                    }
                } else {
                    Self::scan_leaf(&sub_rel, &sub_fd, folder_name, links, &mut by_stem);
                }
            }
        };

        if let Ok(sd_fd) = source_fd.open_rel_dir(&sd.rel) {
            scan_art_parent(&sd.rel, &sd_fd);
        }
        if let Some(sys_name) = sd.dir.file_name().and_then(|n| n.to_str()) {
            for (mname, mfd) in child_dirs_ci_fd(source_fd, "media") {
                for (sname, sfd) in child_dirs_ci_fd(&mfd, sys_name) {
                    let srel = PathBuf::from(&mname).join(&sname);
                    scan_art_parent(&srel, &sfd);
                }
            }
        }
        Self { by_stem }
    }

    fn scan_leaf(
        leaf_rel: &Path,
        leaf_fd: &DirFd,
        folder_name: &str,
        links: &mut usize,
        by_stem: &mut HashMap<String, (PathBuf, u64, crate::layouts::Kind)>,
    ) {
        let Ok(entries) = leaf_fd.read_entries() else { return };
        for entry in entries {
            if entry.kind == EntryKind::Symlink {
                *links += 1;
                continue;
            }
            if entry.kind != EntryKind::File || entry.size == 0 || entry.size > MAX_COVER_BYTES {
                continue;
            }
            let Some(fname) = entry.name.to_str() else { continue };
            let lower = fname.to_ascii_lowercase();
            let is_png = lower.ends_with(".png");
            let is_jpeg = lower.ends_with(".jpg") || lower.ends_with(".jpeg");
            if !is_png && !is_jpeg {
                continue;
            }
            let Some((game_key, kind)) = crate::layouts::listed_picture(folder_name, fname) else { continue };
            if kind > crate::layouts::Kind::Likely {
                continue;
            }
            let pic_rel = join_rel(leaf_rel, Path::new(&entry.name));
            if !is_plain_relative(&pic_rel) {
                continue;
            }
            let replace = match by_stem.get(&game_key) {
                None => true,
                Some((prev_rel, _, prev_kind)) => {
                    kind < *prev_kind
                        || (kind == *prev_kind && is_png && is_jpeg_path(prev_rel))
                }
            };
            if replace {
                by_stem.insert(game_key, (pic_rel, entry.size, kind));
            }
        }
    }

    fn find(&self, stem: &str) -> Option<&(PathBuf, u64, crate::layouts::Kind)> {
        self.by_stem.get(&stem.to_lowercase())
    }
}

pub(crate) fn is_jpeg_path(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case("jpg") || e.eq_ignore_ascii_case("jpeg"))
}

/// Decodes a JPEG (or passes through a misnamed PNG) into a valid PNG byte stream,
/// checking [`crate::image::size_ok`] before allocating decoded pixels.
pub(crate) fn decode_jpeg_to_png(bytes: &[u8]) -> Option<Vec<u8>> {
    if bytes.starts_with(b"\x89PNG\r\n\x1a\n") {
        // Validate PNG header & size bounds.
        let _ = crate::image::png_reader(std::io::Cursor::new(bytes))?;
        return Some(bytes.to_vec());
    }
    let mut decoder = jpeg_decoder::Decoder::new(std::io::Cursor::new(bytes));
    decoder.read_info().ok()?;
    let info = decoder.info()?;
    let (w, h) = (info.width as u32, info.height as u32);
    if !crate::image::size_ok(w, h) {
        return None;
    }
    let px = decoder.decode().ok()?;
    let rgb: Vec<u8> = match info.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => px,
        jpeg_decoder::PixelFormat::L8 => px.iter().flat_map(|&g| [g, g, g]).collect(),
        jpeg_decoder::PixelFormat::CMYK32 => px
            .chunks_exact(4)
            .flat_map(|c| {
                let k = c[3] as u32;
                let r = (c[0] as u32 * k / 255) as u8;
                let g = (c[1] as u32 * k / 255) as u8;
                let b = (c[2] as u32 * k / 255) as u8;
                [r, g, b]
            })
            .collect(),
        _ => return None,
    };
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().ok()?;
        writer.write_image_data(&rgb).ok()?;
    }
    Some(out)
}

/// Safely reads a JPEG cover via `DirFd` (`O_NOFOLLOW`), converts it to PNG in memory, stages
/// into an exclusive temp file, fsyncs, and publishes via `RENAME_NOREPLACE` without ever
/// modifying the source or replacing an existing destination cover.
pub(crate) fn copy_jpeg_cover_as_png_in_dir(
    src_root: &DirFd,
    src_rel: &Path,
    expected_bytes: u64,
    dst_dir: &DirFd,
    created_ancestors: &[DirFd],
    dst_name: &OsStr,
    temp_prefix: &str,
) -> FileCopyOutcome {
    match dst_dir.find_entry_ci(dst_name) {
        Ok(Some(_)) => return FileCopyOutcome::Kept,
        Ok(None) => {}
        Err(e) => return FileCopyOutcome::Failed(e),
    }
    let (mut reader, src_id) = match src_root.open_rel_file_read(src_rel) {
        Ok(v) => v,
        Err(e) => return FileCopyOutcome::Failed(e),
    };
    if src_id.size != expected_bytes || src_id.size == 0 || src_id.size > MAX_COVER_BYTES {
        return FileCopyOutcome::Failed(io::Error::new(io::ErrorKind::InvalidData, "invalid cover size"));
    }
    let mut raw = Vec::with_capacity(src_id.size as usize);
    if let Err(e) = io::Read::take(&mut reader, MAX_COVER_BYTES + 1).read_to_end(&mut raw) {
        return FileCopyOutcome::Failed(e);
    }
    if raw.len() as u64 != expected_bytes {
        return FileCopyOutcome::Failed(io::Error::new(io::ErrorKind::InvalidData, "source cover length changed"));
    }
    let Some(png_bytes) = decode_jpeg_to_png(&raw) else {
        return FileCopyOutcome::Failed(io::Error::new(io::ErrorKind::InvalidData, "unreadable jpeg cover"));
    };
    let mut crc = crc32fast::Hasher::new();
    crc.update(&png_bytes);
    let crc = crc.finalize();
    let mut sha = sha2::Sha256::new();
    sha.update(&png_bytes);
    let sha256 = hex_lower(&sha.finalize());

    let (tmp_name, mut tmp_file, _) = match dst_dir.create_temp_file(temp_prefix, 0o644) {
        Ok(v) => v,
        Err(e) => return FileCopyOutcome::Failed(e),
    };
    let staged = (|| -> io::Result<FileId> {
        tmp_file.write_all(&png_bytes)?;
        tmp_file.sync_all()?;
        FileId::from_file(&tmp_file)
    })();
    drop(tmp_file);
    let tmp_id = match staged {
        Ok(id) => id,
        Err(e) => {
            let _ = dst_dir.unlink_file(OsStr::new(&tmp_name));
            return FileCopyOutcome::Failed(e);
        }
    };
    match dst_dir.rename_no_replace_within(OsStr::new(&tmp_name), dst_name) {
        Ok(PublishNoReplace::Published) => {
            let durable = sync_dirs_checked(dst_dir, created_ancestors).is_ok();
            let file_id = dst_dir.stat_entry(dst_name).map(|s| FileId::from_stat(&s)).unwrap_or(tmp_id);
            FileCopyOutcome::Copied(PublishedFile {
                file_id,
                src_file_id: src_id,
                bytes: png_bytes.len() as u64,
                crc,
                sha256,
                edge_sha256: None,
                durable,
            })
        }
        Ok(PublishNoReplace::PublishedTempLeftBehind(_)) => {
            let _ = sync_dirs_checked(dst_dir, created_ancestors);
            let file_id = dst_dir.stat_entry(dst_name).map(|s| FileId::from_stat(&s)).unwrap_or(tmp_id);
            FileCopyOutcome::Copied(PublishedFile {
                file_id,
                src_file_id: src_id,
                bytes: png_bytes.len() as u64,
                crc,
                sha256,
                edge_sha256: None,
                durable: false,
            })
        }
        Ok(PublishNoReplace::AlreadyExists) => {
            let _ = dst_dir.unlink_file(OsStr::new(&tmp_name));
            FileCopyOutcome::Kept
        }
        Err(e) => {
            let _ = dst_dir.unlink_file(OsStr::new(&tmp_name));
            FileCopyOutcome::Failed(e)
        }
    }
}

fn dst_key(root: &DstRoot, rel: &Path) -> (DstRoot, String) {
    (root.clone(), rel.to_string_lossy().to_lowercase())
}

/// Checks if a destination path already exists (exact or case-insensitive) via its authorized root
/// `DirFd`. Returns `Err` if an ancestor is a symlink or unreadable (unclear state).
fn check_dst_entry(
    roots: &BTreeMap<DstRoot, AuthorizedRoot>,
    dst_root: &DstRoot,
    dst_rel: &Path,
) -> io::Result<Option<(DirFd, OsString, EntryKind, FileId)>> {
    let auth = roots.get(dst_root).ok_or_else(|| io::Error::new(io::ErrorKind::NotFound, "unauthorized root"))?;
    let no_follow = *dst_root == DstRoot::InPlaceSource;
    let parent_rel = dst_rel.parent().unwrap_or_else(|| Path::new(""));
    let Some(name) = dst_rel.file_name() else {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "missing destination filename"));
    };
    let Some(dir_fd) = auth.open_existing_dir(parent_rel, no_follow)? else {
        return Ok(None);
    };
    let Some(entry) = dir_fd.find_entry_ci(name)? else {
        return Ok(None);
    };
    if entry.kind == EntryKind::File {
        let (_, fid) = dir_fd.open_file_read(&entry.name)?;
        Ok(Some((dir_fd, entry.name, entry.kind, fid)))
    } else {
        let st = dir_fd.stat_entry(&entry.name)?;
        Ok(Some((dir_fd, entry.name, entry.kind, FileId::from_stat(&st))))
    }
}

const DIGEST_CACHE_NAME: &str = "digest-cache.json";
const MAX_DIGEST_CACHE_BYTES: u64 = 2 << 20;
const MAX_DIGEST_CACHE_ENTRIES: usize = 4096;

#[cfg(test)]
thread_local! {
    static FULL_COMPARE_READS: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[cfg(test)]
pub(crate) fn reset_full_compare_reads() {
    FULL_COMPARE_READS.set(0);
}

#[cfg(test)]
pub(crate) fn full_compare_reads() -> usize {
    FULL_COMPARE_READS.get()
}

#[cfg(test)]
fn note_full_compare_read() {
    FULL_COMPARE_READS.set(FULL_COMPARE_READS.get().saturating_add(1));
}

#[cfg(not(test))]
fn note_full_compare_read() {}

#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
struct DigestCacheKey {
    dev: u64,
    ino: u64,
    mnt_id: Option<u64>,
    size: u64,
    mtime_sec: i64,
    mtime_nsec: i64,
    ctime_sec: i64,
    ctime_nsec: i64,
    edge: String,
}

impl DigestCacheKey {
    fn from_file(id: FileId, mnt_id: Option<u64>, edge: String) -> Self {
        Self {
            dev: id.dev,
            ino: id.ino,
            mnt_id,
            size: id.size,
            mtime_sec: id.mtime_sec,
            mtime_nsec: id.mtime_nsec,
            ctime_sec: id.ctime_sec,
            ctime_nsec: id.ctime_nsec,
            edge,
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
struct DigestCacheDisk {
    version: u32,
    entries: Vec<(DigestCacheKey, String)>,
}

/// Persistent verified content-digest cache stored under `<data_dir>/card-imports/digest-cache.json`.
/// Entries are strictly keyed by `(dev, ino, mnt_id, size, mtime, ctime, edge_sha256)` so card
/// swaps, renames, or in-place overwrites invalidate cleanly while repeated scans of large
/// unchanged games avoid re-reading hundreds of gigabytes.
#[derive(Default)]
struct DigestCache {
    map: HashMap<DigestCacheKey, String>,
    order: Vec<DigestCacheKey>,
    dirty: bool,
}

impl DigestCache {
    fn load(data_dir: &Path) -> Self {
        let mut cache = Self::default();
        let Ok(data_fd) = DirFd::open_root_allow_mount(data_dir) else { return cache };
        let Ok(dir) = data_fd.open_subdir(OsStr::new("card-imports")) else { return cache };
        let Ok((mut f, id)) = dir.open_file_read(OsStr::new(DIGEST_CACHE_NAME)) else { return cache };
        if id.size == 0 || id.size > MAX_DIGEST_CACHE_BYTES {
            return cache;
        }
        let mut text = String::new();
        if io::Read::take(&mut f, MAX_DIGEST_CACHE_BYTES).read_to_string(&mut text).is_err() {
            return cache;
        }
        let Ok(disk) = serde_json::from_str::<DigestCacheDisk>(&text) else { return cache };
        if disk.version != 1 {
            return cache;
        }
        for (k, v) in disk.entries.into_iter().take(MAX_DIGEST_CACHE_ENTRIES) {
            if v.len() == 64 && k.edge.len() == 64 {
                if !cache.map.contains_key(&k) {
                    cache.order.push(k.clone());
                }
                cache.map.insert(k, v);
            }
        }
        cache
    }

    fn get(&self, key: &DigestCacheKey) -> Option<&str> {
        self.map.get(key).map(String::as_str)
    }

    fn insert(&mut self, key: DigestCacheKey, sha256: String) {
        if self.map.get(&key).is_some_and(|v| v == &sha256) {
            return;
        }
        if !self.map.contains_key(&key) {
            self.order.push(key.clone());
        }
        self.map.insert(key, sha256);
        while self.order.len() > MAX_DIGEST_CACHE_ENTRIES {
            let oldest = self.order.remove(0);
            self.map.remove(&oldest);
        }
        self.dirty = true;
    }

    fn save(&mut self, data_dir: &Path) {
        if !self.dirty || self.map.is_empty() {
            return;
        }
        let Ok(data_fd) = DirFd::open_root_allow_mount(data_dir) else { return };
        let Ok((dir, _)) = data_fd.ensure_rel_dir(Path::new("card-imports")) else { return };
        let entries: Vec<(DigestCacheKey, String)> = self
            .order
            .iter()
            .filter_map(|k| self.map.get(k).map(|v| (k.clone(), v.clone())))
            .collect();
        let disk = DigestCacheDisk { version: 1, entries };
        let Ok(json) = serde_json::to_vec(&disk) else { return };
        let Ok((tmp, mut f, _)) = dir.create_temp_file(".pocket-digest-cache", 0o600) else { return };
        let written = (|| -> io::Result<()> {
            f.write_all(&json)?;
            f.sync_all()?;
            drop(f);
            dir.rename_replace_within(OsStr::new(&tmp), OsStr::new(DIGEST_CACHE_NAME))?;
            Ok(())
        })();
        if written.is_err() {
            let _ = dir.unlink_file(OsStr::new(&tmp));
        } else {
            self.dirty = false;
        }
    }
}

fn compare_open_files_cached(
    mut fa: File,
    ida: FileId,
    mnt_a: Option<u64>,
    mut fb: File,
    idb: FileId,
    mnt_b: Option<u64>,
    use_cache: bool,
    cache: &mut DigestCache,
    stop: &dyn Fn() -> bool,
) -> CompareOutcome {
    if ida.size != idb.size {
        return CompareOutcome::Different;
    }
    if !use_cache || ida.size < DIGEST_CACHE_MIN_BYTES {
        return same_open_files_cancellable(fa, ida, fb, idb, stop);
    }
    if stop() {
        return CompareOutcome::Aborted;
    }
    let Ok(edge_a) = edge_sha256_open_file(&mut fa, ida.size) else { return CompareOutcome::Different };
    let Ok(edge_b) = edge_sha256_open_file(&mut fb, idb.size) else { return CompareOutcome::Different };
    if edge_a != edge_b {
        return CompareOutcome::Different;
    }
    if FileId::from_file(&fa).ok() != Some(ida) || FileId::from_file(&fb).ok() != Some(idb) {
        return CompareOutcome::Different;
    }
    let key_a = DigestCacheKey::from_file(ida, mnt_a, edge_a);
    let key_b = DigestCacheKey::from_file(idb, mnt_b, edge_b);
    let hit_a = cache.get(&key_a).map(str::to_string);
    let hit_b = cache.get(&key_b).map(str::to_string);
    match (hit_a, hit_b) {
        (Some(sa), Some(sb)) => {
            if sa == sb {
                CompareOutcome::Same(sa)
            } else {
                CompareOutcome::Different
            }
        }
        (Some(sa), None) => {
            note_full_compare_read();
            match hash_open_file_cancellable(&mut fb, idb, stop) {
                Ok(Some(sb)) => {
                    cache.insert(key_b, sb.clone());
                    if sa == sb { CompareOutcome::Same(sa) } else { CompareOutcome::Different }
                }
                Ok(None) => CompareOutcome::Aborted,
                Err(_) => CompareOutcome::Different,
            }
        }
        (None, Some(sb)) => {
            note_full_compare_read();
            match hash_open_file_cancellable(&mut fa, ida, stop) {
                Ok(Some(sa)) => {
                    cache.insert(key_a, sa.clone());
                    if sa == sb { CompareOutcome::Same(sa) } else { CompareOutcome::Different }
                }
                Ok(None) => CompareOutcome::Aborted,
                Err(_) => CompareOutcome::Different,
            }
        }
        (None, None) => {
            note_full_compare_read();
            let res = same_open_files_cancellable(fa, ida, fb, idb, stop);
            if let CompareOutcome::Same(ref sha) = res {
                cache.insert(key_a, sha.clone());
                cache.insert(key_b, sha.clone());
            }
            res
        }
    }
}

fn same_source_and_dst_file(
    source_fd: &DirFd,
    src_rel: &Path,
    dst_dir: &DirFd,
    dst_name: &OsStr,
) -> bool {
    let Ok((sf, sid)) = source_fd.open_rel_file_read(src_rel) else { return false };
    let Ok((df, did)) = dst_dir.open_file_read(dst_name) else { return false };
    same_open_files(sf, sid, df, did)
}

fn same_source_and_dst_file_cached(
    source_fd: &DirFd,
    source_mnt_id: Option<u64>,
    src_rel: &Path,
    dst_dir: &DirFd,
    dst_name: &OsStr,
    kind: Kind,
    cache: &mut DigestCache,
    stop: &dyn Fn() -> bool,
) -> CompareOutcome {
    let Ok((sf, sid)) = source_fd.open_rel_file_read(src_rel) else { return CompareOutcome::Different };
    let Ok((df, did)) = dst_dir.open_file_read(dst_name) else { return CompareOutcome::Different };
    let use_cache = matches!(kind, Kind::Game | Kind::Bios);
    let dst_mnt_id = if use_cache && sid.size == did.size && sid.size >= DIGEST_CACHE_MIN_BYTES {
        dst_dir.identity().ok().and_then(|i| i.mnt_id)
    } else {
        None
    };
    compare_open_files_cached(sf, sid, source_mnt_id, df, did, dst_mnt_id, use_cache, cache, stop)
}

fn same_two_source_files_cached(
    source_fd: &DirFd,
    source_mnt_id: Option<u64>,
    rel_a: &Path,
    rel_b: &Path,
    kind: Kind,
    cache: &mut DigestCache,
    stop: &dyn Fn() -> bool,
) -> CompareOutcome {
    let Ok((fa, ida)) = source_fd.open_rel_file_read(rel_a) else { return CompareOutcome::Different };
    let Ok((fb, idb)) = source_fd.open_rel_file_read(rel_b) else { return CompareOutcome::Different };
    let use_cache = matches!(kind, Kind::Game | Kind::Bios);
    compare_open_files_cached(fa, ida, source_mnt_id, fb, idb, source_mnt_id, use_cache, cache, stop)
}

fn same_two_source_files(source_fd: &DirFd, rel_a: &Path, rel_b: &Path) -> bool {
    let Ok((fa, ida)) = source_fd.open_rel_file_read(rel_a) else { return false };
    let Ok((fb, idb)) = source_fd.open_rel_file_read(rel_b) else { return false };
    same_open_files(fa, ida, fb, idb)
}

enum PlaceOutcome {
    Planned(PlannedFile),
    Same(Option<FileId>),
    Conflict,
    CoverKept,
    Aborted,
}

#[allow(clippy::too_many_arguments)]
fn place_single(
    plan: &mut Plan,
    source_fd: &DirFd,
    source_mnt_id: Option<u64>,
    roots: &BTreeMap<DstRoot, AuthorizedRoot>,
    taken: &mut HashMap<(DstRoot, String), PathBuf>,
    cache: &mut DigestCache,
    stop: &dyn Fn() -> bool,
    entry: PlannedFile,
) -> PlaceOutcome {
    if stop() {
        return PlaceOutcome::Aborted;
    }
    let key = dst_key(&entry.dst_root, &entry.dst_rel);
    if let Some(first_src_rel) = taken.get(&key) {
        match same_two_source_files_cached(source_fd, source_mnt_id, first_src_rel, &entry.src_rel, entry.item.kind, cache, stop) {
            CompareOutcome::Same(_) => return PlaceOutcome::Same(None),
            CompareOutcome::Aborted => return PlaceOutcome::Aborted,
            CompareOutcome::Different => {
                if entry.item.kind != Kind::Cover {
                    plan.conflicts.push(entry.item);
                }
                return PlaceOutcome::Conflict;
            }
        }
    }
    match check_dst_entry(roots, &entry.dst_root, &entry.dst_rel) {
        Ok(Some((dst_dir, actual_name, kind, fid))) => {
            if entry.item.kind == Kind::Cover {
                plan.covers_kept += 1;
                return PlaceOutcome::CoverKept;
            }
            if kind == EntryKind::File {
                match same_source_and_dst_file_cached(
                    source_fd,
                    source_mnt_id,
                    &entry.src_rel,
                    &dst_dir,
                    &actual_name,
                    entry.item.kind,
                    cache,
                    stop,
                ) {
                    CompareOutcome::Same(_) => {
                        plan.same.push(entry.item);
                        PlaceOutcome::Same(Some(fid))
                    }
                    CompareOutcome::Aborted => PlaceOutcome::Aborted,
                    CompareOutcome::Different => {
                        plan.conflicts.push(entry.item);
                        PlaceOutcome::Conflict
                    }
                }
            } else {
                plan.conflicts.push(entry.item);
                PlaceOutcome::Conflict
            }
        }
        Ok(None) => {
            taken.insert(key, entry.src_rel.clone());
            PlaceOutcome::Planned(entry)
        }
        // Destination ancestor is a symlink or unreadable -> treat safely as blocked conflict.
        Err(_) => {
            if entry.item.kind != Kind::Cover {
                plan.conflicts.push(entry.item);
            }
            PlaceOutcome::Conflict
        }
    }
}

struct PlannedSaveMember {
    item: Item,
    src_rel: PathBuf,
    dst_rel: PathBuf,
}

#[derive(Default)]
struct SourceFolderBucket {
    srams: Vec<PlannedSaveMember>,
    rtcs: Vec<PlannedSaveMember>,
}

struct SaveUnitEntry {
    system: String,
    dst_root: DstRoot,
    dst_dir_rel: PathBuf,
    stem: String,
    siblings: Vec<String>,
    game_dep: Option<GameDepState>,
    /// Source candidates grouped strictly by source directory (`src_rel.parent()`) so SRAM and
    /// RTC are only ever paired within the same source folder and duplicate differing saves
    /// produce an explicit conflict instead of silently picking one generation.
    sources: BTreeMap<PathBuf, SourceFolderBucket>,
    source_conflict: bool,
    conflict_items: Vec<Item>,
}

fn same_dst_filename(a: &Path, b: &Path) -> bool {
    match (a.file_name().and_then(|n| n.to_str()), b.file_name().and_then(|n| n.to_str())) {
        (Some(x), Some(y)) => x.eq_ignore_ascii_case(y),
        _ => a.file_name() == b.file_name(),
    }
}

fn resolve_save_bucket_sources(
    source_fd: &DirFd,
    mut bucket: SaveUnitEntry,
) -> Result<(Option<PlannedSaveMember>, Option<PlannedSaveMember>), Vec<Item>> {
    let mut all_items: Vec<Item> = Vec::new();
    let mut seen_src: HashSet<PathBuf> = HashSet::new();
    let mut push_unique = |item: Item| {
        if seen_src.insert(item.src.clone()) {
            all_items.push(item);
        }
    };
    for item in std::mem::take(&mut bucket.conflict_items) {
        push_unique(item);
    }

    let mut folder_units: Vec<(Option<PlannedSaveMember>, Option<PlannedSaveMember>)> = Vec::new();
    let mut conflict = bucket.source_conflict;

    for folder in bucket.sources.into_values() {
        for m in folder.srams.iter().chain(folder.rtcs.iter()) {
            push_unique(m.item.clone());
        }
        let sram = {
            let mut list = folder.srams;
            if list.len() > 1 {
                let first = &list[0];
                for other in &list[1..] {
                    if !same_dst_filename(&first.dst_rel, &other.dst_rel)
                        || !same_two_source_files(source_fd, &first.src_rel, &other.src_rel)
                    {
                        conflict = true;
                        break;
                    }
                }
            }
            if list.is_empty() { None } else { Some(list.remove(0)) }
        };
        let rtc = {
            let mut list = folder.rtcs;
            if list.len() > 1 {
                let first = &list[0];
                for other in &list[1..] {
                    if !same_two_source_files(source_fd, &first.src_rel, &other.src_rel) {
                        conflict = true;
                        break;
                    }
                }
            }
            if list.is_empty() { None } else { Some(list.remove(0)) }
        };
        if sram.is_some() || rtc.is_some() {
            folder_units.push((sram, rtc));
        }
    }

    if conflict {
        return Err(all_items);
    }
    if folder_units.is_empty() {
        return Ok((None, None));
    }
    if folder_units.len() > 1 {
        let (ref first_sram, ref first_rtc) = folder_units[0];
        for (other_sram, other_rtc) in &folder_units[1..] {
            let sram_matches = match (first_sram, other_sram) {
                (Some(a), Some(b)) => {
                    same_dst_filename(&a.dst_rel, &b.dst_rel)
                        && same_two_source_files(source_fd, &a.src_rel, &b.src_rel)
                }
                (None, None) => true,
                _ => false,
            };
            let rtc_matches = match (first_rtc, other_rtc) {
                (Some(a), Some(b)) => same_two_source_files(source_fd, &a.src_rel, &b.src_rel),
                (None, None) => true,
                _ => false,
            };
            if !sram_matches || !rtc_matches {
                return Err(all_items);
            }
        }
    }
    Ok(folder_units.remove(0))
}

/// Reads the other card at `source` and says what a copy into `target` would do; `free` tells the free bytes of the file
/// system that holds a folder ([`crate::storage_space::free_space`] on the device). Reads only.
pub fn plan(source: &Path, target: &Target, free: &dyn Fn(&Path) -> Option<u64>) -> Plan {
    plan_with_override_cancellable(source, target, free, None, &|| false)
}

/// Like [`plan`], stopping early if `stop()` returns `true`.
pub fn plan_cancellable(source: &Path, target: &Target, free: &dyn Fn(&Path) -> Option<u64>, stop: &dyn Fn() -> bool) -> Plan {
    plan_with_override_cancellable(source, target, free, None, stop)
}

#[cfg(test)]
pub(crate) fn plan_with_override(
    source: &Path,
    target: &Target,
    free: &dyn Fn(&Path) -> Option<u64>,
    fs_override: Option<FsLimitsOverride>,
) -> Plan {
    plan_with_override_cancellable(source, target, free, fs_override, &|| false)
}

pub(crate) fn plan_with_override_cancellable(
    source: &Path,
    target: &Target,
    free: &dyn Fn(&Path) -> Option<u64>,
    fs_override: Option<FsLimitsOverride>,
    stop: &dyn Fn() -> bool,
) -> Plan {
    let mut plan = Plan { source: source.to_path_buf(), fs_override, ..Default::default() };
    if stop() {
        plan.refusal = Some(Refusal::NothingFound);
        return plan;
    }
    let Ok(source_fd) = DirFd::open_root_no_follow(source) else {
        plan.refusal = Some(Refusal::NothingFound);
        return plan;
    };
    let Ok(source_id) = source_fd.identity() else {
        plan.refusal = Some(Refusal::NothingFound);
        return plan;
    };
    if is_own_place(&source_fd, &source_id, target) {
        plan.refusal = Some(Refusal::SameCard);
        return plan;
    }

    let roots = authorize_target_roots(target, source, &source_id);
    plan.source_id = Some(source_id.clone());
    let mut digest_cache = DigestCache::load(&target.data_dir);

    let mut links = 0usize;
    let mut taken: HashMap<(DstRoot, String), PathBuf> = HashMap::new();
    let mut counts: BTreeMap<String, SystemCount> = BTreeMap::new();
    let mut next_game_id = 1u64;

    let dirs = system_dirs_fd(source, &source_fd, target, &mut links);
    if dirs.iter().any(|d| d.in_place) {
        plan.mode = PlanMode::InPlaceCard;
    }

    let mut game_units: Vec<CopyUnit> = Vec::new();
    let mut save_units_vec: Vec<CopyUnit> = Vec::new();
    let mut bios_units: Vec<CopyUnit> = Vec::new();
    let mut cover_units: Vec<CopyUnit> = Vec::new();

    let mut all_valid_games: Vec<(FoundGame, GameDepState)> = Vec::new();
    let mut other_game: HashSet<(DstRoot, String)> = HashSet::new();
    let mut save_buckets: BTreeMap<(DstRoot, String, String), SaveUnitEntry> = BTreeMap::new();

    for sd in &dirs {
        if stop() {
            plan.refusal = Some(Refusal::NothingFound);
            return plan;
        }
        let mut games = Vec::new();
        let mut beside = Vec::new();
        games_in_fd(source, &source_fd, sd, &mut next_game_id, &mut links, &mut games, &mut beside);
        let entry = counts
            .entry(sd.sys.id.clone())
            .or_insert_with(|| SystemCount { system: sd.sys.id.clone(), name: sd.sys.name.clone(), ..Default::default() });
        let refs: Vec<&FoundGame> = games.iter().collect();
        let n = game_count(&sd.sys.id, &sd.dir, &refs);
        if sd.in_place {
            entry.in_place += n;
        }

        let mut game_dep_by_id: HashMap<u64, GameDepState> = HashMap::new();
        let mut copied_games: Vec<&FoundGame> = Vec::new();
        if !sd.in_place {
            for g in &games {
                let pf = PlannedFile {
                    item: Item { kind: Kind::Game, system: g.system.clone(), src: g.src.clone(), dst: g.dst.clone(), bytes: g.bytes },
                    src_rel: g.src_rel.clone(),
                    dst_root: g.dst_root.clone(),
                    dst_rel: g.dst_rel.clone(),
                    game_id: Some(g.id),
                    game_dep: None,
                    siblings: Vec::new(),
                };
                match place_single(&mut plan, &source_fd, source_id.mnt_id, &roots, &mut taken, &mut digest_cache, stop, pf) {
                    PlaceOutcome::Planned(planned) => {
                        game_dep_by_id.insert(g.id, GameDepState::ToCopy { game_id: g.id });
                        copied_games.push(g);
                        game_units.push(CopyUnit::Single(planned));
                    }
                    PlaceOutcome::Same(Some(existing_fid)) => {
                        game_dep_by_id.insert(
                            g.id,
                            GameDepState::Existing {
                                dst_root: g.dst_root.clone(),
                                dst_rel: g.dst_rel.clone(),
                                src_rel: Some(g.src_rel.clone()),
                                expected_id: existing_fid,
                            },
                        );
                    }
                    PlaceOutcome::Same(None) => {
                        // Duplicate equal game in another folder on the same card: already accounted for.
                        other_game.insert(dst_key(&g.dst_root, &g.dst_rel));
                    }
                    PlaceOutcome::Conflict | PlaceOutcome::CoverKept => {
                        other_game.insert(dst_key(&g.dst_root, &g.dst_rel));
                    }
                    PlaceOutcome::Aborted => {
                        plan.refusal = Some(Refusal::NothingFound);
                        return plan;
                    }
                }
            }
            entry.games += game_count(&sd.sys.id, &sd.dir, &copied_games);
        } else {
            for g in &games {
                game_dep_by_id.insert(
                    g.id,
                    GameDepState::Existing {
                        dst_root: g.dst_root.clone(),
                        dst_rel: g.dst_rel.clone(),
                        src_rel: None,
                        expected_id: g.src_file_id,
                    },
                );
            }
        }

        // Only games that are copied, verified identical, or read in place can receive saves/covers.
        let valid_games: Vec<FoundGame> = games
            .into_iter()
            .filter(|g| !other_game.contains(&dst_key(&g.dst_root, &g.dst_rel)) && game_dep_by_id.contains_key(&g.id))
            .collect();

        // Saves right beside games: detect ambiguous stems in the same folder instead of overwriting.
        if !sd.in_place {
            let mut by_stem: HashMap<(PathBuf, String), Vec<&FoundGame>> = HashMap::new();
            for g in &valid_games {
                if let (Some(p), Some(st)) = (g.src.parent(), g.src.file_stem().and_then(|s| s.to_str())) {
                    by_stem.entry((p.to_path_buf(), st.to_lowercase())).or_default().push(g);
                }
            }
            for save in &beside {
                if save.bytes == 0 || save.bytes > card_save_import::MAX_SAVE_BYTES {
                    continue;
                }
                let Some(stem) = save.src.file_stem().and_then(|s| s.to_str()) else { continue };
                let Some(dir) = save.src.parent() else { continue };
                let inner = Path::new(stem).file_stem().and_then(|s| s.to_str()).unwrap_or(stem);
                let list = by_stem
                    .get(&(dir.to_path_buf(), stem.to_lowercase()))
                    .or_else(|| by_stem.get(&(dir.to_path_buf(), inner.to_lowercase())));
                let Some(list) = list else { continue };
                if list.len() > 1 {
                    plan.conflicts.push(Item {
                        kind: Kind::Save,
                        system: sd.sys.id.clone(),
                        src: save.src.clone(),
                        dst: save.src.clone(),
                        bytes: save.bytes,
                    });
                    continue;
                }
                let game = list[0];
                let shelf = ShelfGame { system: game.system.clone(), path: game.dst.clone() };
                let ext = ext_of(&save.src);
                let Some((dst, _)) = card_save_import::target_for_save(&shelf, &ext) else { continue };
                let Some(dst_fname) = dst.file_name() else { continue };
                let dst_dir_rel = game.dst_rel.parent().unwrap_or_else(|| Path::new("")).to_path_buf();
                let dst_rel = join_rel(&dst_dir_rel, Path::new(dst_fname));
                let Some(game_stem) = game.dst.file_stem().and_then(|s| s.to_str()) else { continue };
                let bkey = (game.dst_root.clone(), dst_dir_rel.to_string_lossy().to_lowercase(), game_stem.to_lowercase());
                let bucket = save_buckets.entry(bkey).or_insert_with(|| SaveUnitEntry {
                    system: game.system.clone(),
                    dst_root: game.dst_root.clone(),
                    dst_dir_rel: dst_dir_rel.clone(),
                    stem: game_stem.to_string(),
                    siblings: sibling_save_names(&shelf),
                    game_dep: game_dep_by_id.get(&game.id).cloned(),
                    sources: BTreeMap::new(),
                    source_conflict: false,
                    conflict_items: Vec::new(),
                });
                let src_folder = save.src_rel.parent().unwrap_or_else(|| Path::new("")).to_path_buf();
                let member = PlannedSaveMember {
                    item: Item { kind: Kind::Save, system: game.system.clone(), src: save.src.clone(), dst, bytes: save.bytes },
                    src_rel: save.src_rel.clone(),
                    dst_rel,
                };
                let folder = bucket.sources.entry(src_folder).or_default();
                if ext == "rtc" {
                    folder.rtcs.push(member);
                } else {
                    folder.srams.push(member);
                }
            }

            // Box art for valid games, strictly via DirFd (no symlink following!).
            let art = SafeArtIndex::collect(&source_fd, sd, &mut links);
            for g in &valid_games {
                let Some(stem) = g.src.file_stem().and_then(|s| s.to_str()) else { continue };
                let Some((pic_rel, pic_bytes, _)) = art.find(stem) else { continue };
                let dst = crate::covers::cover_path(&target.data_dir, &g.system, &g.dst);
                let Ok(dst_rel) = dst.strip_prefix(&target.data_dir) else { continue };
                if !is_plain_relative(dst_rel) {
                    continue;
                }
                let pf = PlannedFile {
                    item: Item { kind: Kind::Cover, system: g.system.clone(), src: source.join(pic_rel), dst: dst.clone(), bytes: *pic_bytes },
                    src_rel: pic_rel.clone(),
                    dst_root: DstRoot::DataDir,
                    dst_rel: dst_rel.to_path_buf(),
                    game_id: None,
                    game_dep: game_dep_by_id.get(&g.id).cloned(),
                    siblings: Vec::new(),
                };
                match place_single(&mut plan, &source_fd, source_id.mnt_id, &roots, &mut taken, &mut digest_cache, stop, pf) {
                    PlaceOutcome::Planned(planned) => {
                        entry.covers += 1;
                        cover_units.push(CopyUnit::Single(planned));
                    }
                    PlaceOutcome::Aborted => {
                        plan.refusal = Some(Refusal::NothingFound);
                        return plan;
                    }
                    _ => {}
                }
            }
        }

        for g in valid_games {
            if let Some(dep) = game_dep_by_id.remove(&g.id) {
                all_valid_games.push((g, dep));
            }
        }
    }

    if stop() {
        plan.refusal = Some(Refusal::NothingFound);
        return plan;
    }

    // Separate save folders (`saves/<system>`, `Saves/<profile>/saves/<core>`, `PSP/SAVEDATA`).
    let shelf: Vec<ShelfGame> = all_valid_games
        .iter()
        .map(|(g, _)| ShelfGame { system: g.system.clone(), path: g.dst.clone() })
        .collect();
    let mut bases = vec![source.to_path_buf()];
    for (rname, _) in child_dirs_ci_fd(&source_fd, "roms") {
        bases.push(source.join(rname));
    }
    let found = card_save_import::scan_in(&bases, &target.roms_root, &shelf);

    // Record ambiguous / conflicting source saves from card_save_import. When a conflict belongs
    // to a matched game that may also have a save beside the ROM, taint that game's save bucket
    // too so neither generation is silently copied.
    for amb in found.ambiguous {
        let bytes = amb
            .src
            .strip_prefix(source)
            .ok()
            .and_then(|rel| source_fd.open_rel_file_read(rel).ok().map(|(_, id)| id.size))
            .unwrap_or(0);
        let item = Item { kind: Kind::Save, system: amb.system.clone(), src: amb.src.clone(), dst: amb.dst.clone(), bytes };
        let matched = (!amb.dst.as_os_str().is_empty()).then(|| {
            all_valid_games.iter().find(|(g, _)| {
                g.dst.parent() == amb.dst.parent()
                    && g.dst.file_stem().and_then(|s| s.to_str()).is_some_and(|gs| {
                        amb.dst.file_stem().and_then(|s| s.to_str()).is_some_and(|ds| gs.eq_ignore_ascii_case(ds))
                    })
            })
        }).flatten();
        if let Some((game, dep)) = matched {
            if let Some(game_stem) = game.dst.file_stem().and_then(|s| s.to_str()) {
                let dst_dir_rel = game.dst_rel.parent().unwrap_or_else(|| Path::new("")).to_path_buf();
                let shelf_g = ShelfGame { system: game.system.clone(), path: game.dst.clone() };
                let bkey = (game.dst_root.clone(), dst_dir_rel.to_string_lossy().to_lowercase(), game_stem.to_lowercase());
                let bucket = save_buckets.entry(bkey).or_insert_with(|| SaveUnitEntry {
                    system: game.system.clone(),
                    dst_root: game.dst_root.clone(),
                    dst_dir_rel,
                    stem: game_stem.to_string(),
                    siblings: sibling_save_names(&shelf_g),
                    game_dep: Some(dep.clone()),
                    sources: BTreeMap::new(),
                    source_conflict: true,
                    conflict_items: Vec::new(),
                });
                bucket.source_conflict = true;
                bucket.conflict_items.push(item);
                continue;
            }
        }
        plan.conflicts.push(item);
    }

    // Merge non-PSP saves from card_save_import into our unified SaveUnitEntry buckets!
    for copy in found.to_copy.into_iter().chain(found.present) {
        if copy.system.eq_ignore_ascii_case("psp")
            || copy.dst.components().any(|c| c.as_os_str().eq_ignore_ascii_case("SAVEDATA"))
        {
            continue;
        }
        let Ok(src_rel) = copy.src.strip_prefix(source).map(Path::to_path_buf) else { continue };
        if !is_plain_relative(&src_rel) {
            continue;
        }
        let Ok((_, sid)) = source_fd.open_rel_file_read(&src_rel) else { continue };
        if sid.size == 0 || sid.size > card_save_import::MAX_SAVE_BYTES {
            continue;
        }
        // Locate the matched game to inherit its exact root, relative path, and dependency!
        let matched = all_valid_games.iter().find(|(g, _)| {
            g.dst.parent() == copy.dst.parent()
                && g.dst.file_stem().and_then(|s| s.to_str()).is_some_and(|gs| {
                    copy.dst.file_stem().and_then(|s| s.to_str()).is_some_and(|ds| gs.eq_ignore_ascii_case(ds))
                })
        });
        let Some((game, dep)) = matched else { continue };
        let Some(dst_fname) = copy.dst.file_name() else { continue };
        let dst_dir_rel = game.dst_rel.parent().unwrap_or_else(|| Path::new("")).to_path_buf();
        let dst_rel = join_rel(&dst_dir_rel, Path::new(dst_fname));
        let Some(game_stem) = game.dst.file_stem().and_then(|s| s.to_str()) else { continue };
        let shelf_g = ShelfGame { system: game.system.clone(), path: game.dst.clone() };
        let bkey = (game.dst_root.clone(), dst_dir_rel.to_string_lossy().to_lowercase(), game_stem.to_lowercase());
        let bucket = save_buckets.entry(bkey).or_insert_with(|| SaveUnitEntry {
            system: game.system.clone(),
            dst_root: game.dst_root.clone(),
            dst_dir_rel: dst_dir_rel.clone(),
            stem: game_stem.to_string(),
            siblings: sibling_save_names(&shelf_g),
            game_dep: Some(dep.clone()),
            sources: BTreeMap::new(),
            source_conflict: false,
            conflict_items: Vec::new(),
        });
        let ext = ext_of(&copy.dst);
        let src_folder = src_rel.parent().unwrap_or_else(|| Path::new("")).to_path_buf();
        let member = PlannedSaveMember {
            item: Item { kind: Kind::Save, system: game.system.clone(), src: copy.src, dst: copy.dst, bytes: sid.size },
            src_rel,
            dst_rel,
        };
        let folder = bucket.sources.entry(src_folder).or_default();
        if ext == "rtc" {
            folder.rtcs.push(member);
        } else {
            folder.srams.push(member);
        }
    }

    // Resolve every battery SaveUnitEntry atomically (SRAM, DS, SRAM+RTC).
    for bucket in save_buckets.into_values() {
        let system = bucket.system.clone();
        let dst_root = bucket.dst_root.clone();
        let dst_dir_rel = bucket.dst_dir_rel.clone();
        let stem = bucket.stem.clone();
        let siblings = bucket.siblings.clone();
        let game_dep = bucket.game_dep.clone();

        let (resolved_sram, resolved_rtc) = match resolve_save_bucket_sources(&source_fd, bucket) {
            Ok(pair) => pair,
            Err(conflicting_items) => {
                plan.conflicts.extend(conflicting_items);
                continue;
            }
        };

        let Some(auth) = roots.get(&dst_root) else { continue };
        let no_follow = dst_root == DstRoot::InPlaceSource;

        // Inspect all siblings in destination dir (recovering any stale journal first).
        let dst_dir_opt = auth.open_existing_dir(&dst_dir_rel, no_follow);
        let mut occupied_siblings: Vec<(OsString, EntryKind)> = Vec::new();
        let mut unclear = false;
        let dst_dir_fd = match dst_dir_opt {
            Ok(Some(dfd)) => {
                recover_all_pair_journals_in_dir(&dfd);
                for sib in &siblings {
                    match dfd.find_entry_ci(OsStr::new(sib)) {
                        Ok(Some(e)) => occupied_siblings.push((e.name, e.kind)),
                        Ok(None) => {}
                        Err(_) => {
                            unclear = true;
                            break;
                        }
                    }
                }
                Some(dfd)
            }
            Ok(None) => None,
            Err(_) => {
                unclear = true;
                None
            }
        };

        // Never copy an orphan `.rtc` without a paired SRAM.
        if resolved_sram.is_none() {
            if let Some(rtc) = resolved_rtc {
                plan.conflicts.push(rtc.item);
            }
            continue;
        }

        if unclear || !occupied_siblings.is_empty() {
            // Whole unit is occupied or unclear: classify as Same ONLY when destination has the
            // EXACT same present files as source and every single one matches byte-for-byte!
            let is_exact_same = if unclear || dst_dir_fd.is_none() {
                false
            } else {
                let dfd = dst_dir_fd.as_ref().unwrap();
                let mut expected_count = 0usize;
                let mut all_match = true;
                for m in resolved_sram.iter().chain(resolved_rtc.iter()) {
                    expected_count += 1;
                    let fname = m.dst_rel.file_name().unwrap_or_default();
                    match dfd.find_entry_ci(fname) {
                        Ok(Some(ent)) if ent.kind == EntryKind::File => {
                            if !same_source_and_dst_file(&source_fd, &m.src_rel, dfd, &ent.name) {
                                all_match = false;
                            }
                        }
                        _ => all_match = false,
                    }
                }
                all_match && occupied_siblings.len() == expected_count
            };
            for m in resolved_sram.into_iter().chain(resolved_rtc.into_iter()) {
                if is_exact_same {
                    plan.same.push(m.item);
                } else {
                    plan.conflicts.push(m.item);
                }
            }
            continue;
        }

        // Destination unit is completely empty! Plan atomically as SavePair or Single.
        let mut inc_save = |sys_id: &str, count: usize| {
            if let Some(sys) = target.catalog.iter().find(|s| s.id == sys_id) {
                counts
                    .entry(sys_id.to_string())
                    .or_insert_with(|| SystemCount { system: sys_id.to_string(), name: sys.name.clone(), ..Default::default() })
                    .saves += count;
            }
        };

        match (resolved_sram, resolved_rtc) {
            (Some(sram), Some(rtc)) => {
                let sk = dst_key(&dst_root, &sram.dst_rel);
                let rk = dst_key(&dst_root, &rtc.dst_rel);
                if taken.contains_key(&sk) || taken.contains_key(&rk) {
                    plan.conflicts.push(sram.item);
                    plan.conflicts.push(rtc.item);
                    continue;
                }
                taken.insert(sk, sram.src_rel.clone());
                taken.insert(rk, rtc.src_rel.clone());
                inc_save(&system, 2);
                save_units_vec.push(CopyUnit::SavePair {
                    sram: PlannedFile {
                        item: sram.item,
                        src_rel: sram.src_rel,
                        dst_root: dst_root.clone(),
                        dst_rel: sram.dst_rel,
                        game_id: None,
                        game_dep: game_dep.clone(),
                        siblings: siblings.clone(),
                    },
                    rtc: PlannedFile {
                        item: rtc.item,
                        src_rel: rtc.src_rel,
                        dst_root: dst_root.clone(),
                        dst_rel: rtc.dst_rel,
                        game_id: None,
                        game_dep: game_dep.clone(),
                        siblings: siblings.clone(),
                    },
                    dst_root,
                    dst_dir_rel,
                    stem,
                    siblings,
                    game_dep,
                });
            }
            (Some(sram), None) => {
                let pf = PlannedFile {
                    item: sram.item,
                    src_rel: sram.src_rel,
                    dst_root,
                    dst_rel: sram.dst_rel,
                    game_id: None,
                    game_dep,
                    siblings,
                };
                match place_single(&mut plan, &source_fd, source_id.mnt_id, &roots, &mut taken, &mut digest_cache, stop, pf) {
                    PlaceOutcome::Planned(planned) => {
                        inc_save(&system, 1);
                        save_units_vec.push(CopyUnit::Single(planned));
                    }
                    PlaceOutcome::Aborted => {
                        plan.refusal = Some(Refusal::NothingFound);
                        return plan;
                    }
                    _ => {}
                }
            }
            (None, _) => {}
        }
    }

    // Resolve PSP Save-ID directories atomically (whole Save-ID directory per slot!).
    for unit in found.psp_units {
        let Ok(src_dir_rel) = unit.src_dir.strip_prefix(source) else { continue };
        if !is_plain_relative(src_dir_rel) {
            continue;
        }
        let (dst_root, dst_savedata_rel) = if let Ok(rel) = unit.dst_savedata.strip_prefix(&target.roms_root) {
            if rel.as_os_str().is_empty() || is_plain_relative(rel) {
                (DstRoot::RomsRoot, rel.to_path_buf())
            } else {
                continue;
            }
        } else if plan.mode == PlanMode::InPlaceCard && unit.dst_savedata.strip_prefix(source).is_ok() {
            let rel = unit.dst_savedata.strip_prefix(source).unwrap();
            if rel.as_os_str().is_empty() || is_plain_relative(rel) {
                (DstRoot::InPlaceSource, rel.to_path_buf())
            } else {
                continue;
            }
        } else if let Some(psp_sys) = target.catalog.iter().find(|s| s.id == "psp") {
            if let Ok(rel) = unit.dst_savedata.strip_prefix(&psp_sys.path) {
                (DstRoot::SystemDir("psp".to_string()), rel.to_path_buf())
            } else {
                continue;
            }
        } else {
            continue;
        };

        let mut slot_files: Vec<(PathBuf, PlannedFile)> = Vec::new();
        for f in &unit.files {
            let Ok(rel_in_slot) = f.src.strip_prefix(&unit.src_dir) else { break };
            let Ok(src_rel) = f.src.strip_prefix(source) else { break };
            if !is_plain_relative(rel_in_slot) || !is_plain_relative(src_rel) {
                break;
            }
            let Ok((_, sid)) = source_fd.open_rel_file_read(src_rel) else { break };
            if sid.size > card_save_import::MAX_SAVE_BYTES {
                break;
            }
            let dst_rel = dst_savedata_rel.join(&unit.save_id).join(rel_in_slot);
            slot_files.push((
                rel_in_slot.to_path_buf(),
                PlannedFile {
                    item: Item { kind: Kind::Save, system: "psp".to_string(), src: f.src.clone(), dst: f.dst.clone(), bytes: sid.size },
                    src_rel: src_rel.to_path_buf(),
                    dst_root: dst_root.clone(),
                    dst_rel,
                    game_id: None,
                    game_dep: None,
                    siblings: Vec::new(),
                },
            ));
        }
        if unit.files.is_empty() {
            continue;
        }
        // One file that can't be taken along leaves the whole slot where it is: without it here it would be a broken save.
        if slot_files.len() != unit.files.len() {
            eprintln!("card import: {} can't be read whole, left out", unit.src_dir.display());
            plan.conflicts.extend(unit.files.iter().map(|f| Item { kind: Kind::Save, system: "psp".to_string(), src: f.src.clone(), dst: f.dst.clone(), bytes: 0 }));
            continue;
        }

        let Some(auth) = roots.get(&dst_root) else { continue };
        let existing_slot = auth
            .open_existing_dir(&dst_savedata_rel, false)
            .and_then(|opt| match opt {
                Some(dfd) => match dfd.find_entry_ci(OsStr::new(&unit.save_id))? {
                    Some(ent) if ent.kind == EntryKind::Dir => Ok(Some(Some(dfd.open_subdir(&ent.name)?))),
                    Some(_) => Ok(Some(None)),
                    None => Ok(None),
                },
                None => Ok(None),
            });

        match existing_slot {
            Ok(Some(Some(dst_slot_fd))) => {
                let is_same = source_fd
                    .open_rel_dir(src_dir_rel)
                    .ok()
                    .is_some_and(|src_slot_fd| psp_dirs_identical(&src_slot_fd, &dst_slot_fd));
                for (_, pf) in slot_files {
                    if is_same {
                        plan.same.push(pf.item);
                    } else {
                        plan.conflicts.push(pf.item);
                    }
                }
            }
            Ok(Some(None)) | Err(_) => {
                for (_, pf) in slot_files {
                    plan.conflicts.push(pf.item);
                }
            }
            Ok(None) => {
                let slot_key = dst_key(&dst_root, &dst_savedata_rel.join(&unit.save_id));
                if taken.contains_key(&slot_key) {
                    for (_, pf) in slot_files {
                        plan.conflicts.push(pf.item);
                    }
                    continue;
                }
                taken.insert(slot_key, src_dir_rel.to_path_buf());
                if let Some(sys) = target.catalog.iter().find(|s| s.id == "psp") {
                    counts
                        .entry("psp".to_string())
                        .or_insert_with(|| SystemCount { system: "psp".to_string(), name: sys.name.clone(), ..Default::default() })
                        .saves += slot_files.len();
                }
                save_units_vec.push(CopyUnit::PspSaveDir {
                    save_id: unit.save_id,
                    src_dir_rel: src_dir_rel.to_path_buf(),
                    dst_root,
                    dst_savedata_rel,
                    files: slot_files,
                });
            }
        }
    }

    // BIOS files, into this handheld's BIOS folder under the same relative names.
    let own_bios_id = DirFd::open_root_allow_mount(&target.bios_dir).ok().and_then(|d| d.identity().ok());
    for (bdir_rel, bdir_fd) in bios_dirs_fd(&source_fd) {
        if stop() {
            plan.refusal = Some(Refusal::NothingFound);
            return plan;
        }
        if own_bios_id.as_ref().is_some_and(|own| bdir_fd.identity().ok().is_some_and(|id| id.same_dir(own))) {
            continue;
        }
        for (src, src_rel, dst_rel, bytes) in bios_files_fd(source, &bdir_rel, &bdir_fd, &mut links) {
            let pf = PlannedFile {
                item: Item { kind: Kind::Bios, system: String::new(), src, dst: target.bios_dir.join(&dst_rel), bytes },
                src_rel,
                dst_root: DstRoot::BiosDir,
                dst_rel,
                game_id: None,
                game_dep: None,
                siblings: Vec::new(),
            };
            match place_single(&mut plan, &source_fd, source_id.mnt_id, &roots, &mut taken, &mut digest_cache, stop, pf) {
                PlaceOutcome::Planned(planned) => {
                    plan.bios += 1;
                    bios_units.push(CopyUnit::Single(planned));
                }
                PlaceOutcome::Aborted => {
                    plan.refusal = Some(Refusal::NothingFound);
                    return plan;
                }
                _ => {}
            }
        }
    }

    digest_cache.save(&target.data_dir);

    // Assemble execution units in dependency order: Games -> Saves (pairs & PSP dirs) -> BIOS -> Covers.
    let mut all_units = Vec::new();
    game_units.sort_by(|a, b| unit_sort_key(a).cmp(&unit_sort_key(b)));
    save_units_vec.sort_by(|a, b| unit_sort_key(a).cmp(&unit_sort_key(b)));
    bios_units.sort_by(|a, b| unit_sort_key(a).cmp(&unit_sort_key(b)));
    cover_units.sort_by(|a, b| unit_sort_key(a).cmp(&unit_sort_key(b)));
    all_units.extend(game_units);
    all_units.extend(save_units_vec);
    all_units.extend(bios_units);
    all_units.extend(cover_units);

    for u in &all_units {
        push_unit_items(u, &mut plan.copy);
    }

    // Compute writes_to_source using real mount identity overlap!
    plan.writes_to_source_flag = all_units.iter().any(|u| {
        let r = unit_dst_root(u);
        *r == DstRoot::InPlaceSource
            || roots.get(r).is_some_and(|auth| auth.anchor_id.overlaps(&source_id))
    });
    plan.units = all_units;
    plan.roots = roots;
    plan.systems = counts.into_values().filter(|c| c.games + c.in_place + c.saves + c.covers > 0).collect();
    plan.systems.sort_by(|a, b| a.name.to_lowercase().cmp(&b.name.to_lowercase()));
    plan.links_skipped = links;
    plan.need = plan.copy.iter().map(|i| i.bytes).sum();

    if !plan.found_anything() {
        plan.refusal = Some(Refusal::NothingFound);
        return plan;
    }

    let (disk_need, free_min, refusal) = evaluate_space_and_limits(&plan.units, &plan.roots, Some(free), plan.fs_override);
    plan.disk_need = disk_need;
    plan.free = free_min;
    plan.refusal = refusal;
    plan
}

fn unit_sort_key(u: &CopyUnit) -> PathBuf {
    match u {
        CopyUnit::Single(f) => f.item.dst.clone(),
        CopyUnit::SavePair { sram, .. } => sram.item.dst.clone(),
        CopyUnit::PspSaveDir { dst_savedata_rel, save_id, .. } => dst_savedata_rel.join(save_id),
    }
}

fn unit_dst_root(u: &CopyUnit) -> &DstRoot {
    match u {
        CopyUnit::Single(f) => &f.dst_root,
        CopyUnit::SavePair { dst_root, .. } => dst_root,
        CopyUnit::PspSaveDir { dst_root, .. } => dst_root,
    }
}

fn push_unit_items(u: &CopyUnit, out: &mut Vec<Item>) {
    match u {
        CopyUnit::Single(f) => out.push(f.item.clone()),
        CopyUnit::SavePair { sram, rtc, .. } => {
            out.push(sram.item.clone());
            out.push(rtc.item.clone());
        }
        CopyUnit::PspSaveDir { files, .. } => {
            for (_, pf) in files {
                out.push(pf.item.clone());
            }
        }
    }
}

/// Evaluates cluster-rounded disk usage, new directory overhead, pair journal overhead, receipt
/// overhead, filesystem file-size limits (FAT32 4 GiB - 1), and free space on every destination
/// filesystem. Unknown free space refuses with [`Refusal::SpaceUnknown`].
fn evaluate_space_and_limits(
    units: &[CopyUnit],
    roots: &BTreeMap<DstRoot, AuthorizedRoot>,
    free_fn: Option<&dyn Fn(&Path) -> Option<u64>>,
    fs_override: Option<FsLimitsOverride>,
) -> (u64, Option<u64>, Option<Refusal>) {
    if units.is_empty() {
        return (0, None, None);
    }

    struct DevBucket {
        anchor_path: PathBuf,
        fs: FsSpace,
        free_bytes: Option<u64>,
        bytes: u64,
        new_dirs: HashSet<PathBuf>,
        journals: u64,
    }

    let mut by_dev: BTreeMap<u64, DevBucket> = BTreeMap::new();
    let resolve_fs = |root_key: &DstRoot| -> Option<(u64, PathBuf, FsSpace, Option<u64>)> {
        let auth = roots.get(root_key)?;
        let no_follow = *root_key == DstRoot::InPlaceSource;
        let fd = auth.open_verified(no_follow).ok()?;
        let mut space = fd.fs_space().ok()?;
        if let Some(ov) = fs_override {
            space.block_size = ov.block_size.max(512);
            if ov.max_file_size.is_some() {
                space.max_file_size = ov.max_file_size;
            }
        }
        let queried_free = if let Some(ov) = fs_override.and_then(|o| o.free_override) {
            ov
        } else if let Some(f) = free_fn {
            f(&auth.anchor_path)
        } else {
            Some(space.free_bytes)
        };
        Some((auth.anchor_id.dev, auth.anchor_path.clone(), space, queried_free))
    };

    let mut total_items = 0u64;
    for unit in units {
        let root_key = unit_dst_root(unit);
        let Some((dev, anchor_path, fs, queried_free)) = resolve_fs(root_key) else {
            return (0, None, Some(Refusal::SpaceUnknown));
        };
        let bucket = by_dev.entry(dev).or_insert_with(|| DevBucket {
            anchor_path,
            fs,
            free_bytes: queried_free,
            bytes: 0,
            new_dirs: HashSet::new(),
            journals: 0,
        });
        let block = bucket.fs.block_size;

        let mut add_file = |item: &Item, dst_rel: &Path| -> Option<Refusal> {
            total_items += 1;
            if let Some(limit) = bucket.fs.max_file_size {
                if item.bytes > limit {
                    let name = item.dst.file_name().and_then(|n| n.to_str()).unwrap_or("file").to_string();
                    return Some(Refusal::FileTooLarge { name, bytes: item.bytes, limit });
                }
            }
            bucket.bytes = bucket.bytes.saturating_add(round_to_cluster(item.bytes, block));
            // Account for destination subdirectories that do not yet exist.
            if let Some(auth) = roots.get(root_key) {
                let mut cur = PathBuf::new();
                for comp in dst_rel.parent().unwrap_or_else(|| Path::new("")).components() {
                    if let Component::Normal(c) = comp {
                        cur.push(c);
                        let candidate = auth.full_path.join(&cur);
                        if !bucket.new_dirs.contains(&candidate) && fs::symlink_metadata(&candidate).is_err() {
                            bucket.new_dirs.insert(candidate);
                        }
                    }
                }
            }
            None
        };

        match unit {
            CopyUnit::Single(pf) => {
                if let Some(r) = add_file(&pf.item, &pf.dst_rel) {
                    return (0, None, Some(r));
                }
            }
            CopyUnit::SavePair { sram, rtc, .. } => {
                if let Some(r) = add_file(&sram.item, &sram.dst_rel) {
                    return (0, None, Some(r));
                }
                if let Some(r) = add_file(&rtc.item, &rtc.dst_rel) {
                    return (0, None, Some(r));
                }
                bucket.journals += 1;
            }
            CopyUnit::PspSaveDir { save_id, dst_savedata_rel, files, .. } => {
                for (_, pf) in files {
                    if let Some(r) = add_file(&pf.item, &pf.dst_rel) {
                        return (0, None, Some(r));
                    }
                }
                if let Some(auth) = roots.get(root_key) {
                    bucket.new_dirs.insert(auth.full_path.join(dst_savedata_rel).join(save_id));
                }
            }
        }
    }

    // Account for the durable progress receipt on `data_dir`'s filesystem.
    if let Some((dev, anchor_path, fs, queried_free)) = resolve_fs(&DstRoot::DataDir) {
        let receipt_est = 512u64.saturating_add(total_items.saturating_mul(384));
        let bucket = by_dev.entry(dev).or_insert_with(|| DevBucket {
            anchor_path,
            fs,
            free_bytes: queried_free,
            bytes: 0,
            new_dirs: HashSet::new(),
            journals: 0,
        });
        bucket.bytes = bucket.bytes.saturating_add(round_to_cluster(receipt_est, bucket.fs.block_size));
    }

    let mut total_disk_need = 0u64;
    let mut min_free: Option<u64> = None;
    let mut refusal: Option<Refusal> = None;

    for bucket in by_dev.values() {
        let _ = &bucket.anchor_path;
        let dir_overhead = (bucket.new_dirs.len() as u64).saturating_mul(bucket.fs.block_size);
        let journal_overhead = bucket.journals.saturating_mul(bucket.fs.block_size);
        let dev_bytes = bucket.bytes.saturating_add(dir_overhead).saturating_add(journal_overhead);
        total_disk_need = total_disk_need.saturating_add(dev_bytes);

        let Some(have) = bucket.free_bytes else {
            return (total_disk_need, None, Some(Refusal::SpaceUnknown));
        };
        min_free = Some(min_free.map_or(have, |m| m.min(have)));
        let need_with_spare = dev_bytes.saturating_add(ROOM_TO_SPARE);
        if need_with_spare > have && refusal.is_none() {
            refusal = Some(Refusal::NoRoom { need: need_with_spare, free: have });
        }
    }

    (total_disk_need, min_free, refusal)
}

// ---- copying & durable progress receipt ---------------------------------------------------------------------------------

#[cfg(test)]
pub(crate) fn set_before_publish(hook: Option<Box<dyn FnOnce()>>) {
    card_save_import::set_before_publish_hook(hook);
}

#[cfg(test)]
pub(crate) fn set_spoil_copy(on: bool) {
    card_save_import::set_spoil_staged_copy(on);
}

#[cfg(test)]
pub(crate) fn set_force_enospc(on: bool) {
    card_save_import::set_force_write_enospc(on);
}

/// One line of a receipt.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ReceiptLine {
    pub kind: Kind,
    pub system: String,
    pub src: PathBuf,
    pub dst: PathBuf,
    pub bytes: u64,
    /// For a copied file: its CRC-32.
    pub crc: Option<u32>,
    /// For a copied file: its SHA-256 hex digest.
    pub sha256: Option<String>,
    /// `copied`, `copied_unconfirmed`, `same`, `kept` or `failed`.
    pub status: String,
    /// Whether file + directory durability sync completed cleanly.
    pub durable: bool,
    /// Authorized destination root tag (`roms`, `bios`, `data`, `system:<id>`, `in_place`).
    pub root: Option<String>,
    pub root_dev: Option<u64>,
    pub root_ino: Option<u64>,
    /// Relative path under `root` (strictly normal components).
    pub rel: Option<PathBuf>,
    pub dst_dev: Option<u64>,
    pub dst_ino: Option<u64>,
    pub dst_mtime: Option<(i64, i64)>,
    pub dst_ctime: Option<(i64, i64)>,
    /// Optional PSP Save-ID folder relative to `root` so empty undone Save-ID folders can be tidied.
    pub unit_dir: Option<PathBuf>,
}

/// What one run copied, kept and could not copy: written durably as JSON in `<data>/card-imports/`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Receipt {
    pub source: PathBuf,
    pub at: u64,
    pub stopped: bool,
    pub in_progress: bool,
    pub lines: Vec<ReceiptLine>,
}

impl Receipt {
    pub fn to_json(&self) -> String {
        let lines: Vec<serde_json::Value> = self
            .lines
            .iter()
            .map(|l| {
                serde_json::json!({
                    "kind": l.kind.word(),
                    "system": l.system,
                    "src": l.src.to_string_lossy(),
                    "dst": l.dst.to_string_lossy(),
                    "bytes": l.bytes,
                    "crc32": l.crc.map(|c| format!("{c:08x}")),
                    "sha256": l.sha256,
                    "status": l.status,
                    "durable": l.durable,
                    "root": l.root,
                    "root_dev": l.root_dev,
                    "root_ino": l.root_ino,
                    "rel": l.rel.as_ref().map(|p| p.to_string_lossy()),
                    "dst_dev": l.dst_dev,
                    "dst_ino": l.dst_ino,
                    "dst_mtime": l.dst_mtime.map(|(s, n)| serde_json::json!([s, n])),
                    "dst_ctime": l.dst_ctime.map(|(s, n)| serde_json::json!([s, n])),
                    "unit_dir": l.unit_dir.as_ref().map(|p| p.to_string_lossy()),
                })
            })
            .collect();
        let doc = serde_json::json!({
            "version": 2,
            "what": "pocket-ui card import",
            "source": self.source.to_string_lossy(),
            "at": self.at,
            "stopped": self.stopped,
            "in_progress": self.in_progress,
            "files": lines,
        });
        serde_json::to_string_pretty(&doc).unwrap_or_default()
    }

    pub fn from_json(text: &str) -> Option<Receipt> {
        let doc: serde_json::Value = serde_json::from_str(text).ok()?;
        if doc["version"].as_u64() != Some(2) {
            return None;
        }
        let parse_ts = |v: &serde_json::Value| -> Option<(i64, i64)> {
            let arr = v.as_array()?;
            if arr.len() != 2 {
                return None;
            }
            Some((arr[0].as_i64()?, arr[1].as_i64()?))
        };
        let lines = doc["files"]
            .as_array()?
            .iter()
            .map(|l| {
                let rel = match &l["rel"] {
                    serde_json::Value::Null => None,
                    serde_json::Value::String(s) => {
                        let p = PathBuf::from(s);
                        if !is_plain_relative(&p) {
                            return None;
                        }
                        Some(p)
                    }
                    _ => return None,
                };
                let unit_dir = match &l["unit_dir"] {
                    serde_json::Value::Null => None,
                    serde_json::Value::String(s) => {
                        let p = PathBuf::from(s);
                        if !is_plain_relative(&p) {
                            return None;
                        }
                        Some(p)
                    }
                    _ => return None,
                };
                Some(ReceiptLine {
                    kind: Kind::from_word(l["kind"].as_str()?)?,
                    system: l["system"].as_str().unwrap_or_default().to_string(),
                    src: PathBuf::from(l["src"].as_str()?),
                    dst: PathBuf::from(l["dst"].as_str()?),
                    bytes: l["bytes"].as_u64()?,
                    crc: l["crc32"].as_str().and_then(|c| u32::from_str_radix(c, 16).ok()),
                    sha256: l["sha256"].as_str().map(str::to_string),
                    status: l["status"].as_str()?.to_string(),
                    durable: l["durable"].as_bool().unwrap_or(false),
                    root: l["root"].as_str().map(str::to_string),
                    root_dev: l["root_dev"].as_u64(),
                    root_ino: l["root_ino"].as_u64(),
                    rel,
                    dst_dev: l["dst_dev"].as_u64(),
                    dst_ino: l["dst_ino"].as_u64(),
                    dst_mtime: parse_ts(&l["dst_mtime"]),
                    dst_ctime: parse_ts(&l["dst_ctime"]),
                    unit_dir,
                })
            })
            .collect::<Option<Vec<_>>>()?;
        Some(Receipt {
            source: PathBuf::from(doc["source"].as_str()?),
            at: doc["at"].as_u64()?,
            stopped: doc["stopped"].as_bool().unwrap_or(false),
            in_progress: doc["in_progress"].as_bool().unwrap_or(false),
            lines,
        })
    }
}

/// The folder of the receipts.
pub fn receipts_dir(data_dir: &Path) -> PathBuf {
    data_dir.join("card-imports")
}

fn now() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn is_enospc(e: &io::Error) -> bool {
    matches!(e.raw_os_error(), Some(libc::ENOSPC | libc::EDQUOT))
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum GameStatus {
    Ready,
    Conflict,
    Failed,
}

fn verify_game_dep(
    dep: &GameDepState,
    game_statuses: &HashMap<u64, GameStatus>,
    source_fd: &DirFd,
    roots: &BTreeMap<DstRoot, AuthorizedRoot>,
) -> GameStatus {
    match dep {
        GameDepState::ToCopy { game_id } => game_statuses.get(game_id).copied().unwrap_or(GameStatus::Failed),
        GameDepState::Existing { dst_root, dst_rel, src_rel, expected_id } => {
            let Some(auth) = roots.get(dst_root) else { return GameStatus::Failed };
            let no_follow = *dst_root == DstRoot::InPlaceSource;
            let Ok(Some(dir_fd)) = auth.open_existing_dir(dst_rel.parent().unwrap_or_else(|| Path::new("")), no_follow) else {
                return GameStatus::Conflict;
            };
            let Some(fname) = dst_rel.file_name() else { return GameStatus::Conflict };
            let Ok((dst_file, live_id)) = dir_fd.open_file_read(fname) else {
                return GameStatus::Conflict;
            };
            if live_id == *expected_id {
                return GameStatus::Ready;
            }
            if let Some(srel) = src_rel {
                if let Ok((src_file, sid)) = source_fd.open_rel_file_read(srel) {
                    if same_open_files(src_file, sid, dst_file, live_id) {
                        return GameStatus::Ready;
                    }
                }
            }
            GameStatus::Conflict
        }
    }
}

struct ReceiptWriter {
    dir: DirFd,
    created_ancestors: Vec<DirFd>,
    name: String,
    full_path: PathBuf,
}

impl ReceiptWriter {
    fn open(data_dir: &Path, at: u64) -> io::Result<Self> {
        let data_fd = DirFd::open_root_allow_mount(data_dir)?;
        let (dir, created_ancestors) = data_fd.ensure_rel_dir(Path::new("card-imports"))?;
        let mut n = 0usize;
        let name = loop {
            let cand = if n == 0 { format!("import-{at}.json") } else { format!("import-{at}-{n}.json") };
            match dir.stat_entry(OsStr::new(&cand)) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => break cand,
                _ => n += 1,
            }
        };
        let full_path = receipts_dir(data_dir).join(&name);
        Ok(Self { dir, created_ancestors, name, full_path })
    }

    fn flush(&self, receipt: &Receipt) -> io::Result<()> {
        let bytes = receipt.to_json();
        let (tmp, mut f, _) = self.dir.create_temp_file(".pocket-receipt", 0o600)?;
        let res = (|| -> io::Result<()> {
            f.write_all(bytes.as_bytes())?;
            f.sync_all()?;
            drop(f);
            self.dir.rename_replace_within(OsStr::new(&tmp), OsStr::new(&self.name))?;
            sync_dirs_checked(&self.dir, &self.created_ancestors)?;
            Ok(())
        })();
        if res.is_err() {
            let _ = self.dir.unlink_file(OsStr::new(&tmp));
        }
        res
    }
}

/// Copies what `plan` says. `progress(done, total)` after each file; `stop()` is asked between atomic units.
/// Re-verifies source and destination root mount identities and live free space before copying the first file.
pub fn apply(plan: &Plan, data_dir: &Path, mut progress: impl FnMut(usize, usize), stop: impl Fn() -> bool) -> Outcome {
    let mut out = Outcome { refusal: plan.refusal.clone(), wrote_to_source: plan.writes_to_source(), ..Default::default() };
    if plan.refusal.is_some() {
        return out;
    }

    // Re-verify source handle and mount identity before writing anything!
    let Some(planned_src_id) = &plan.source_id else {
        out.refusal = Some(Refusal::CardChanged);
        return out;
    };
    let Ok(source_fd) = DirFd::open_root_no_follow(&plan.source) else {
        out.refusal = Some(Refusal::CardChanged);
        return out;
    };
    let Ok(live_src_id) = source_fd.identity() else {
        out.refusal = Some(Refusal::CardChanged);
        return out;
    };
    if !live_src_id.same_root(planned_src_id) {
        out.refusal = Some(Refusal::CardChanged);
        return out;
    }

    // Re-verify every authorized destination root mount identity!
    for (key, auth) in &plan.roots {
        let no_follow = *key == DstRoot::InPlaceSource;
        if auth.open_verified(no_follow).is_err() {
            out.refusal = Some(Refusal::CardChanged);
            return out;
        }
    }

    // Re-check live free space and filesystem limits directly on the verified handles before starting.
    let (_, _, live_refusal) = evaluate_space_and_limits(&plan.units, &plan.roots, None, plan.fs_override);
    if let Some(r) = live_refusal {
        out.refusal = Some(r);
        return out;
    }

    // Acquire shared advisory lock inside card-imports so apply and undo never race.
    let _lock = DirFd::open_root_allow_mount(data_dir)
        .ok()
        .and_then(|d| d.ensure_rel_dir(Path::new("card-imports")).ok().map(|(c, _)| c))
        .and_then(|c| c.flock_exclusive(OsStr::new(".import.lock")).ok());

    let mut receipt = Receipt { source: plan.source.clone(), at: now(), in_progress: true, ..Default::default() };
    let mut writer_slot: Option<ReceiptWriter> = None;
    let mut digest_cache = DigestCache::load(data_dir);

    let make_line = |item: &Item,
                     root: Option<&DstRoot>,
                     rel: Option<&Path>,
                     roots: &BTreeMap<DstRoot, AuthorizedRoot>,
                     pub_info: Option<&card_save_import::PublishedFile>,
                     status: &str,
                     unit_dir: Option<PathBuf>|
     -> ReceiptLine {
        let auth = root.and_then(|r| roots.get(r));
        ReceiptLine {
            kind: item.kind,
            system: item.system.clone(),
            src: item.src.clone(),
            dst: item.dst.clone(),
            bytes: pub_info.map_or(item.bytes, |p| p.bytes),
            crc: pub_info.map(|p| p.crc),
            sha256: pub_info.map(|p| p.sha256.clone()),
            status: status.to_string(),
            durable: pub_info.is_some_and(|p| p.durable),
            root: root.map(DstRoot::tag),
            root_dev: auth.map(|a| a.anchor_id.dev),
            root_ino: auth.map(|a| a.anchor_id.ino),
            rel: rel.map(Path::to_path_buf),
            dst_dev: pub_info.map(|p| p.file_id.dev),
            dst_ino: pub_info.map(|p| p.file_id.ino),
            dst_mtime: pub_info.map(|p| (p.file_id.mtime_sec, p.file_id.mtime_nsec)),
            dst_ctime: pub_info.map(|p| (p.file_id.ctime_sec, p.file_id.ctime_nsec)),
            unit_dir,
        }
    };

    for item in &plan.conflicts {
        out.kept += 1;
        if item.kind == Kind::Save {
            out.kept_saves += 1;
        }
        receipt.lines.push(make_line(item, None, None, &plan.roots, None, "kept", None));
    }
    out.same = plan.same.len();

    let flush_receipt = |receipt: &Receipt, writer_slot: &mut Option<ReceiptWriter>, out: &mut Outcome| {
        if receipt.lines.is_empty() {
            return;
        }
        if writer_slot.is_none() {
            match ReceiptWriter::open(data_dir, receipt.at) {
                Ok(w) => *writer_slot = Some(w),
                Err(_) => {
                    out.receipt_failed = true;
                    return;
                }
            }
        }
        if let Some(w) = writer_slot.as_ref() {
            if w.flush(receipt).is_err() {
                out.receipt_failed = true;
            } else {
                out.receipt = Some(w.full_path.clone());
            }
        }
    };

    let mut game_statuses: HashMap<u64, GameStatus> = HashMap::new();
    let total = plan.copy.len();
    let mut done_files = 0usize;
    let mut since_flush = 0usize;

    for unit in &plan.units {
        if stop() {
            out.stopped = true;
            break;
        }
        let mut flush_now = false;
        let mut hit_enospc = false;

        match unit {
            CopyUnit::Single(pf) => {
                if let Some(dep) = &pf.game_dep {
                    match verify_game_dep(dep, &game_statuses, &source_fd, &plan.roots) {
                        GameStatus::Ready => {}
                        GameStatus::Conflict => {
                            if pf.item.kind == Kind::Save {
                                out.kept += 1;
                                out.kept_saves += 1;
                                receipt.lines.push(make_line(&pf.item, Some(&pf.dst_root), Some(&pf.dst_rel), &plan.roots, None, "kept", None));
                            }
                            done_files += 1;
                            progress(done_files, total);
                            continue;
                        }
                        GameStatus::Failed => {
                            out.failed += 1;
                            receipt.lines.push(make_line(&pf.item, Some(&pf.dst_root), Some(&pf.dst_rel), &plan.roots, None, "failed", None));
                            done_files += 1;
                            progress(done_files, total);
                            continue;
                        }
                    }
                }

                let no_follow = pf.dst_root == DstRoot::InPlaceSource;
                let res = (|| -> io::Result<(Option<u64>, FileCopyOutcome)> {
                    let auth = plan.roots.get(&pf.dst_root).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing root"))?;
                    let parent_rel = pf.dst_rel.parent().unwrap_or_else(|| Path::new(""));
                    let fname = pf.dst_rel.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing name"))?;
                    let (dst_dir, created) = auth.ensure_dir(parent_rel, no_follow)?;
                    let dst_mnt_id = dst_dir.identity().ok().and_then(|i| i.mnt_id);
                    let outcome = if pf.item.kind == Kind::Cover && is_jpeg_path(&pf.src_rel) {
                        copy_jpeg_cover_as_png_in_dir(
                            &source_fd,
                            &pf.src_rel,
                            pf.item.bytes,
                            &dst_dir,
                            &created,
                            fname,
                            ".pocket-card-import",
                        )
                    } else {
                        copy_single_file_in_dir(
                            &source_fd,
                            &pf.src_rel,
                            pf.item.bytes,
                            &dst_dir,
                            &created,
                            fname,
                            ".pocket-card-import",
                            pf.item.kind.verified(),
                            &pf.siblings,
                        )
                    };
                    Ok((dst_mnt_id, outcome))
                })();

                match res {
                    Ok((dst_mnt_id, FileCopyOutcome::Copied(p))) => {
                        if let Some(gid) = pf.game_id {
                            game_statuses.insert(gid, GameStatus::Ready);
                        }
                        if matches!(pf.item.kind, Kind::Game | Kind::Bios) && p.bytes >= DIGEST_CACHE_MIN_BYTES {
                            if let Some(ref edge) = p.edge_sha256 {
                                digest_cache.insert(
                                    DigestCacheKey::from_file(p.src_file_id, live_src_id.mnt_id, edge.clone()),
                                    p.sha256.clone(),
                                );
                                digest_cache.insert(
                                    DigestCacheKey::from_file(p.file_id, dst_mnt_id, edge.clone()),
                                    p.sha256.clone(),
                                );
                            }
                        }
                        if p.durable {
                            out.copied += 1;
                            if pf.item.kind == Kind::Save {
                                out.copied_saves += 1;
                            }
                            receipt.lines.push(make_line(&pf.item, Some(&pf.dst_root), Some(&pf.dst_rel), &plan.roots, Some(&p), "copied", None));
                        } else {
                            out.unconfirmed += 1;
                            receipt.lines.push(make_line(&pf.item, Some(&pf.dst_root), Some(&pf.dst_rel), &plan.roots, Some(&p), "copied_unconfirmed", None));
                        }
                        if pf.item.kind.verified() {
                            flush_now = true;
                        }
                    }
                    Ok((_, FileCopyOutcome::Same)) => {
                        if let Some(gid) = pf.game_id {
                            game_statuses.insert(gid, GameStatus::Ready);
                        }
                        out.same += 1;
                    }
                    Ok((_, FileCopyOutcome::Kept)) => {
                        if let Some(gid) = pf.game_id {
                            game_statuses.insert(gid, GameStatus::Conflict);
                        }
                        out.kept += 1;
                        if pf.item.kind == Kind::Save {
                            out.kept_saves += 1;
                        }
                        receipt.lines.push(make_line(&pf.item, Some(&pf.dst_root), Some(&pf.dst_rel), &plan.roots, None, "kept", None));
                    }
                    Ok((_, FileCopyOutcome::Failed(e))) | Err(e) => {
                        if let Some(gid) = pf.game_id {
                            game_statuses.insert(gid, GameStatus::Failed);
                        }
                        out.failed += 1;
                        receipt.lines.push(make_line(&pf.item, Some(&pf.dst_root), Some(&pf.dst_rel), &plan.roots, None, "failed", None));
                        if is_enospc(&e) {
                            hit_enospc = true;
                        }
                    }
                }
                done_files += 1;
                since_flush += 1;
                progress(done_files, total);
            }
            CopyUnit::SavePair { sram, rtc, dst_root, dst_dir_rel, stem, siblings, game_dep } => {
                if let Some(dep) = game_dep {
                    match verify_game_dep(dep, &game_statuses, &source_fd, &plan.roots) {
                        GameStatus::Ready => {}
                        GameStatus::Conflict => {
                            out.kept += 2;
                            out.kept_saves += 2;
                            receipt.lines.push(make_line(&sram.item, Some(dst_root), Some(&sram.dst_rel), &plan.roots, None, "kept", None));
                            receipt.lines.push(make_line(&rtc.item, Some(dst_root), Some(&rtc.dst_rel), &plan.roots, None, "kept", None));
                            done_files += 2;
                            progress(done_files, total);
                            continue;
                        }
                        GameStatus::Failed => {
                            out.failed += 2;
                            receipt.lines.push(make_line(&sram.item, Some(dst_root), Some(&sram.dst_rel), &plan.roots, None, "failed", None));
                            receipt.lines.push(make_line(&rtc.item, Some(dst_root), Some(&rtc.dst_rel), &plan.roots, None, "failed", None));
                            done_files += 2;
                            progress(done_files, total);
                            continue;
                        }
                    }
                }

                let no_follow = *dst_root == DstRoot::InPlaceSource;
                let res = (|| -> io::Result<PairCopyOutcome> {
                    let auth = plan.roots.get(dst_root).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing root"))?;
                    let (dst_dir, created) = auth.ensure_dir(dst_dir_rel, no_follow)?;
                    let sram_name = sram.dst_rel.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing sram name"))?;
                    let rtc_name = rtc.dst_rel.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing rtc name"))?;
                    Ok(copy_save_pair_in_dir(
                        &source_fd,
                        &sram.src_rel,
                        sram.item.bytes,
                        &source_fd,
                        &rtc.src_rel,
                        rtc.item.bytes,
                        &dst_dir,
                        &created,
                        sram_name,
                        rtc_name,
                        stem,
                        siblings,
                        ".pocket-card-import",
                    ))
                })();

                match res {
                    Ok(PairCopyOutcome::Copied { sram: ps, rtc: pr }) => {
                        for (pf, pub_f) in [(sram, &ps), (rtc, &pr)] {
                            if pub_f.durable {
                                out.copied += 1;
                                out.copied_saves += 1;
                                receipt.lines.push(make_line(&pf.item, Some(dst_root), Some(&pf.dst_rel), &plan.roots, Some(pub_f), "copied", None));
                            } else {
                                out.unconfirmed += 1;
                                receipt.lines.push(make_line(&pf.item, Some(dst_root), Some(&pf.dst_rel), &plan.roots, Some(pub_f), "copied_unconfirmed", None));
                            }
                        }
                        flush_now = true;
                    }
                    Ok(PairCopyOutcome::Same) => out.same += 2,
                    Ok(PairCopyOutcome::Kept) => {
                        out.kept += 2;
                        out.kept_saves += 2;
                        receipt.lines.push(make_line(&sram.item, Some(dst_root), Some(&sram.dst_rel), &plan.roots, None, "kept", None));
                        receipt.lines.push(make_line(&rtc.item, Some(dst_root), Some(&rtc.dst_rel), &plan.roots, None, "kept", None));
                    }
                    Ok(PairCopyOutcome::Failed(e)) | Err(e) => {
                        out.failed += 2;
                        receipt.lines.push(make_line(&sram.item, Some(dst_root), Some(&sram.dst_rel), &plan.roots, None, "failed", None));
                        receipt.lines.push(make_line(&rtc.item, Some(dst_root), Some(&rtc.dst_rel), &plan.roots, None, "failed", None));
                        if is_enospc(&e) {
                            hit_enospc = true;
                        }
                    }
                }
                done_files += 2;
                since_flush += 2;
                progress(done_files, total);
            }
            CopyUnit::PspSaveDir { save_id, src_dir_rel, dst_root, dst_savedata_rel, files } => {
                let no_follow = *dst_root == DstRoot::InPlaceSource;
                let rel_sizes: Vec<(PathBuf, u64)> = files.iter().map(|(r, pf)| (r.clone(), pf.item.bytes)).collect();
                let res = (|| -> io::Result<PspDirCopyOutcome> {
                    let src_slot_fd = source_fd.open_rel_dir(src_dir_rel)?;
                    let auth = plan.roots.get(dst_root).ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing root"))?;
                    let (dst_savedata_fd, created) = auth.ensure_dir(dst_savedata_rel, no_follow)?;
                    Ok(copy_psp_savedir_in_dir(
                        &src_slot_fd,
                        &dst_savedata_fd,
                        &created,
                        OsStr::new(save_id),
                        &rel_sizes,
                        ".pocket-card-import-psp",
                    ))
                })();

                let unit_rel = dst_savedata_rel.join(save_id);
                match res {
                    Ok(PspDirCopyOutcome::Copied { files: pub_files }) => {
                        for ((_, pf), (_, pub_f)) in files.iter().zip(pub_files.iter()) {
                            if pub_f.durable {
                                out.copied += 1;
                                out.copied_saves += 1;
                                receipt.lines.push(make_line(
                                    &pf.item,
                                    Some(dst_root),
                                    Some(&pf.dst_rel),
                                    &plan.roots,
                                    Some(pub_f),
                                    "copied",
                                    Some(unit_rel.clone()),
                                ));
                            } else {
                                out.unconfirmed += 1;
                                receipt.lines.push(make_line(
                                    &pf.item,
                                    Some(dst_root),
                                    Some(&pf.dst_rel),
                                    &plan.roots,
                                    Some(pub_f),
                                    "copied_unconfirmed",
                                    Some(unit_rel.clone()),
                                ));
                            }
                        }
                        flush_now = true;
                    }
                    Ok(PspDirCopyOutcome::AlreadyPresent) => {
                        for (_, pf) in files {
                            out.kept += 1;
                            out.kept_saves += 1;
                            receipt.lines.push(make_line(&pf.item, Some(dst_root), Some(&pf.dst_rel), &plan.roots, None, "kept", None));
                        }
                    }
                    Ok(PspDirCopyOutcome::Failed(e)) | Err(e) => {
                        for (_, pf) in files {
                            out.failed += 1;
                            receipt.lines.push(make_line(&pf.item, Some(dst_root), Some(&pf.dst_rel), &plan.roots, None, "failed", None));
                        }
                        if is_enospc(&e) {
                            hit_enospc = true;
                        }
                    }
                }
                done_files += files.len();
                since_flush += files.len();
                progress(done_files, total);
            }
        }

        if hit_enospc {
            out.out_of_space = true;
            out.stopped = true;
            flush_receipt(&receipt, &mut writer_slot, &mut out);
            break;
        }
        if flush_now || since_flush >= 16 {
            flush_receipt(&receipt, &mut writer_slot, &mut out);
            since_flush = 0;
        }
    }

    receipt.stopped = out.stopped;
    receipt.in_progress = false;
    flush_receipt(&receipt, &mut writer_slot, &mut out);
    digest_cache.save(data_dir);
    out
}

// ---- hardened undo with trusted root binding, identity + SHA-256 verification, lock, and save quarantine ----------------

/// What taking an import back did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Undone {
    pub removed: usize,
    /// Copied files that changed since (or had mismatched/unclear identity): they stay untouched.
    pub changed: usize,
    /// Copied files that are gone already.
    pub gone: usize,
    /// Saves moved into recoverable quarantine under `<data>/card-imports/quarantine/` before removal.
    pub quarantined: usize,
}

fn resolve_trusted_root_for_undo(tag: &str, target: &Target, source: &Path) -> Option<(DirFd, u64, u64)> {
    let root = DstRoot::from_tag(tag)?;
    let path: &Path = match &root {
        DstRoot::RomsRoot => &target.roms_root,
        DstRoot::BiosDir => &target.bios_dir,
        DstRoot::DataDir => &target.data_dir,
        DstRoot::SystemDir(id) => &target.catalog.iter().find(|s| s.id == *id)?.path,
        DstRoot::InPlaceSource => {
            // Only allow in-place undo when the source is explicitly listed in target.read_in_place
            // (or contains a read_in_place folder directly).
            let src_fd = DirFd::open_root_no_follow(source).ok()?;
            let src_id = src_fd.identity().ok()?;
            let allowed = target.read_in_place.iter().any(|p| {
                DirFd::open_root_allow_mount(p)
                    .ok()
                    .and_then(|d| d.identity().ok())
                    .is_some_and(|id| id.overlaps(&src_id))
            });
            if !allowed {
                return None;
            }
            let st = src_fd.stat().ok()?;
            return Some((src_fd, st.st_dev as u64, st.st_ino as u64));
        }
    };
    let fd = DirFd::open_root_allow_mount(path).ok()?;
    let st = fd.stat().ok()?;
    Some((fd, st.st_dev as u64, st.st_ino as u64))
}

fn quarantine_open_file(
    quarantine_root: &DirFd,
    sub_rel: &Path,
    file: &mut File,
    expected_bytes: u64,
    expected_sha: &str,
) -> io::Result<()> {
    use std::io::{Seek, SeekFrom};
    file.seek(SeekFrom::Start(0))?;
    let parent_rel = sub_rel.parent().unwrap_or_else(|| Path::new(""));
    let fname = sub_rel.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing quarantine name"))?;
    let (qdir, created) = quarantine_root.ensure_rel_dir(parent_rel)?;
    let (tmp, mut out, _) = qdir.create_temp_file(".quarantine", 0o600)?;
    let written = (|| -> io::Result<()> {
        let mut buf = vec![0u8; 256 << 10];
        let mut sha = sha2::Sha256::new();
        let mut total = 0u64;
        loop {
            let n = card_save_import::read_full_file(file, &mut buf)?;
            if n == 0 {
                break;
            }
            use sha2::Digest;
            sha.update(&buf[..n]);
            out.write_all(&buf[..n])?;
            total = total.saturating_add(n as u64);
        }
        if total != expected_bytes || card_save_import::hex_lower(&sha.finalize()) != expected_sha {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "quarantine copy mismatch"));
        }
        out.sync_all()?;
        drop(out);
        qdir.rename_replace_within(OsStr::new(&tmp), fname)?;
        sync_dirs_checked(&qdir, &created)?;
        Ok(())
    })();
    if written.is_err() {
        let _ = qdir.unlink_file(OsStr::new(&tmp));
    }
    written
}

/// Takes back the import recorded in the receipt at `path`, strictly constrained to authorized roots
/// in `target`.
///
/// * Rejects receipts outside `<target.data_dir>/card-imports/`, symlinks, and non-normal relative paths.
/// * Verifies root `(dev, ino)`, file `(dev, ino, size, mtime, ctime)`, CRC-32, and SHA-256 on open
///   descriptors under a shared exclusive lock.
/// * Copies undone saves into a durable quarantine under `<data>/card-imports/quarantine/` before
///   removing them from the save path.
pub fn undo(path: &Path, target: &Target) -> io::Result<Undone> {
    let data_fd = DirFd::open_root_allow_mount(&target.data_dir)?;
    let receipts_fd = data_fd.open_subdir(OsStr::new("card-imports"))?;
    let expected_dir = receipts_dir(&target.data_dir);
    let rel_receipt = path
        .strip_prefix(&expected_dir)
        .map_err(|_| io::Error::new(io::ErrorKind::PermissionDenied, "receipt must reside in card-imports"))?;
    if !is_plain_relative(rel_receipt) || rel_receipt.components().count() != 1 {
        return Err(io::Error::new(io::ErrorKind::PermissionDenied, "invalid receipt path"));
    }
    let receipt_name = rel_receipt.file_name().ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "missing receipt name"))?;
    let _lock = receipts_fd.flock_exclusive(OsStr::new(".import.lock"))?;

    let (mut rf, rid) = receipts_fd.open_file_read(receipt_name)?;
    if rid.size == 0 || rid.size > MAX_RECEIPT_BYTES {
        return Err(io::Error::new(io::ErrorKind::InvalidData, "invalid receipt size"));
    }
    let mut text = String::new();
    io::Read::take(&mut rf, MAX_RECEIPT_BYTES).read_to_string(&mut text)?;
    let receipt = Receipt::from_json(&text)
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidData, "not a valid card import receipt"))?;

    let receipt_stem = Path::new(receipt_name)
        .file_stem()
        .and_then(|s| s.to_str())
        .unwrap_or("import");
    let mut quarantine_root: Option<DirFd> = None;

    let mut out = Undone::default();
    let mut empty_unit_dirs: Vec<(String, PathBuf)> = Vec::new();

    for line in receipt.lines.iter().filter(|l| l.status == "copied" || l.status == "copied_unconfirmed") {
        let (Some(root_tag), Some(rel), Some(exp_root_dev), Some(exp_root_ino)) =
            (line.root.as_deref(), line.rel.as_deref(), line.root_dev, line.root_ino)
        else {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "receipt line lacks root binding"));
        };
        if !is_plain_relative(rel) {
            return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid relative path in receipt"));
        }
        let (Some(exp_crc), Some(exp_sha), Some(exp_dev), Some(exp_ino), Some(exp_mt), Some(exp_ct)) = (
            line.crc,
            line.sha256.as_deref(),
            line.dst_dev,
            line.dst_ino,
            line.dst_mtime,
            line.dst_ctime,
        ) else {
            out.changed += 1;
            continue;
        };

        let Some((root_fd, live_rdev, live_rino)) = resolve_trusted_root_for_undo(root_tag, target, &receipt.source) else {
            return Err(io::Error::new(io::ErrorKind::PermissionDenied, "unauthorized target root in receipt"));
        };
        if live_rdev != exp_root_dev || live_rino != exp_root_ino {
            out.changed += 1;
            continue;
        }

        let parent_rel = rel.parent().unwrap_or_else(|| Path::new(""));
        let Some(fname) = rel.file_name() else {
            out.changed += 1;
            continue;
        };
        let parent_fd = match root_fd.open_rel_dir(parent_rel) {
            Ok(d) => d,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                out.gone += 1;
                continue;
            }
            Err(_) => {
                out.changed += 1;
                continue;
            }
        };
        let (mut file, fid) = match parent_fd.open_file_read(fname) {
            Ok(v) => v,
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                out.gone += 1;
                continue;
            }
            Err(_) => {
                out.changed += 1;
                continue;
            }
        };

        let expected_fid = FileId {
            dev: exp_dev,
            ino: exp_ino,
            size: line.bytes,
            mtime_sec: exp_mt.0,
            mtime_nsec: exp_mt.1,
            ctime_sec: exp_ct.0,
            ctime_nsec: exp_ct.1,
        };
        if fid != expected_fid {
            out.changed += 1;
            continue;
        }

        let Ok((read_len, crc, sha)) = hash_open_file(&mut file, Some(line.bytes)) else {
            out.changed += 1;
            continue;
        };
        if read_len != line.bytes || crc != exp_crc || sha != exp_sha {
            out.changed += 1;
            continue;
        }

        // For saves, write a verified recoverable copy into quarantine BEFORE unlinking.
        if line.kind == Kind::Save {
            if quarantine_root.is_none() {
                let (q, created) = receipts_fd.ensure_rel_dir(&Path::new("quarantine").join(receipt_stem))?;
                let _ = sync_dirs_checked(&q, &created);
                quarantine_root = Some(q);
            }
            let qrel = Path::new(&root_tag.replace(':', "_")).join(rel);
            quarantine_open_file(quarantine_root.as_ref().unwrap(), &qrel, &mut file, line.bytes, exp_sha)?;
            out.quarantined += 1;
        }

        // Re-check directory entry identity immediately before unlinking to close TOCTOU window.
        let Ok(st_now) = parent_fd.stat_entry(fname) else {
            out.changed += 1;
            continue;
        };
        if FileId::from_stat(&st_now) != fid {
            out.changed += 1;
            continue;
        }
        parent_fd.unlink_file(fname)?;
        let _ = parent_fd.sync_checked();
        out.removed += 1;

        if let Some(udir) = &line.unit_dir {
            empty_unit_dirs.push((root_tag.to_string(), udir.clone()));
        }
    }

    // Best-effort tidy of now-empty PSP Save-ID directories whose files were all undone.
    for (root_tag, udir) in empty_unit_dirs {
        if let Some((root_fd, _, _)) = resolve_trusted_root_for_undo(&root_tag, target, &receipt.source) {
            if let (Some(parent), Some(name)) = (udir.parent(), udir.file_name()) {
                if let Ok(pfd) = root_fd.open_rel_dir(parent) {
                    let _ = pfd.unlink_dir(name);
                }
            }
        }
    }

    Ok(out)
}

// ---- finding the other card ---------------------------------------------------------------------------------------------

fn is_real_dir(path: &Path) -> bool {
    DirFd::open_root_no_follow(path).is_ok()
}

fn identity_no_follow(path: &Path) -> Option<(u64, u64)> {
    DirFd::open_root_no_follow(path).ok().and_then(|d| dir_dev_ino(&d))
}

/// Where another card or USB drive can be: the games card in the second slot (`library::games_card_root`, ROCKNIX's
/// `/storage/games-external`), a ROCKNIX card in the second slot ([`ROCKNIX_SECOND_SLOT`]) and drives mounted under `/var/media`, `/media` and `/run/media/<user>`.
/// `POCKETUI_CARD_IMPORT_SOURCES` (folders split by `:`) stands in for them (tests, the virtual device).
pub fn candidates() -> Vec<PathBuf> {
    if let Ok(named) = std::env::var("POCKETUI_CARD_IMPORT_SOURCES") {
        return named.split(':').filter(|s| !s.trim().is_empty()).map(PathBuf::from).filter(|p| is_real_dir(p)).collect();
    }
    let mut out: Vec<PathBuf> = Vec::new();
    out.extend(crate::library::games_card_root());
    out.push(PathBuf::from(SECOND_SLOT));
    out.extend(crate::migration::rocknix_tf2_root());
    let children = |dir: &str| -> Vec<PathBuf> {
        let Ok(dfd) = DirFd::open_root_allow_mount(Path::new(dir)) else { return Vec::new() };
        let Ok(entries) = dfd.read_entries() else { return Vec::new() };
        entries
            .into_iter()
            .filter(|e| e.kind == EntryKind::Dir)
            .map(|e| Path::new(dir).join(e.name))
            .collect()
    };
    out.extend(children("/var/media"));
    out.extend(children("/media"));
    for user in children("/run/media") {
        out.extend(children(&user.to_string_lossy()));
    }
    let mut seen = HashSet::new();
    out.into_iter().filter(|p| is_real_dir(p)).filter(|p| identity_no_follow(p).is_none_or(|id| seen.insert(id))).collect()
}

/// The second card slot's mount on the image (ROCKNIX's automount), where another handheld's card usually is.
pub const SECOND_SLOT: &str = "/storage/games-external";

/// Where pocket-ui OS shows the storage of a ROCKNIX card in the second slot: mounted read-only (deploy/baseos/start.sh), so
/// copying from it can't change that card.
pub const ROCKNIX_SECOND_SLOT: &str = crate::migration::ROCKNIX_TF2_ROOT;

/// A ROCKNIX card with a games folder is in the second slot: the first start offers to copy from it
/// (`setup::Setup::with_rocknix_card`).
pub fn rocknix_card() -> bool {
    crate::migration::rocknix_tf2_root().is_some_and(|top| rocknix_games(&top))
}

/// Whether the ROCKNIX storage at `top` has a folder of a system in `roms`.
fn rocknix_games(top: &Path) -> bool {
    let Ok(fd) = DirFd::open_root_allow_mount(top) else { return false };
    child_dirs_ci_fd(&fd, "roms").iter().any(|(_, roms)| roms.read_entries().is_ok_and(|all| all.iter().any(|e| e.kind == EntryKind::Dir)))
}

/// Is `path` the card in the second slot (its mount, ROCKNIX's own storage there, or the games card's top
/// `library::games_card_root` names)?
pub fn second_slot(path: &Path) -> bool {
    path == Path::new(SECOND_SLOT) || path == Path::new(ROCKNIX_SECOND_SLOT) || crate::library::games_card_root().is_some_and(|top| top == path)
}

/// [`plan`] for each of [`candidates`], keeping those with anything on them (and a card refused as this handheld's own).
pub fn plans(target: &Target) -> Vec<Plan> {
    plans_cancellable(target, &|| false)
}

/// Like [`plans`], stopping early if `stop()` becomes `true`.
pub fn plans_cancellable(target: &Target, stop: &dyn Fn() -> bool) -> Vec<Plan> {
    let free = |p: &Path| crate::storage_space::free_space(p).map(|(free, _)| free);
    let mut out = Vec::new();
    for c in candidates() {
        if stop() {
            break;
        }
        let p = plan_cancellable(&c, target, &free, stop);
        if stop() {
            break;
        }
        if p.found_anything() || matches!(p.refusal, Some(Refusal::SameCard | Refusal::SpaceUnknown | Refusal::FileTooLarge { .. })) {
            out.push(p);
        }
    }
    out
}

#[cfg(test)]
#[path = "sd_import_tests.rs"]
mod tests;
