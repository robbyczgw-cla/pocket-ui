//! The note a save's replacement leaves on the card before anything of the game changes: `<data>/romm/ops/<game>-<save>.json`.
//! It says what was there, what comes, which moments make way, and the version of RomM's that both sides agree on
//! afterwards: always RomM's head at that time ([`Op::base`]), also when the save that comes is an older version. An end of
//! the process at any step is then finished or taken back by what lies in the save's place ([`settle`]):
//!
//! | In place | Not placed yet | Placed |
//! |---|---|---|
//! | the new save | the rename is confirmed | the book is written |
//! | the old one | the moments go back, the note goes | the card lost the rename: ask |
//! | another one | somebody else wrote: ask | played on since: the book is written |
//!
//! Every moment made way before the save's rename, so no start in between resumes an old Continue over the new save.

use super::*;

const DIR: &str = "ops";

/// Where a place keeps its save, for finishing a replacement at the game's start.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Files {
    pub save: PathBuf,
    /// What the game's lock is made of (`moments::outside::lock_key`).
    pub base: PathBuf,
    /// The save history's root, whose own journal goes first.
    #[serde(default)]
    pub history: Option<PathBuf>,
}

/// A moment (or its picture or note) that makes way. Its size and time say that a name still means this very file (a card
/// without inode numbers of its own gives others after a restart).
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Park {
    pub from: PathBuf,
    pub to: PathBuf,
    len: u64,
    at: u64,
}

fn stamp(path: &Path) -> std::io::Result<Option<(u64, u64)>> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_file() => Ok(Some((m.len(), file_time(&m)))),
        Ok(_) => Err(std::io::Error::other(format!("{} is not a plain file", path.display()))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e),
    }
}

impl Park {
    /// None: there is nothing at `from`.
    pub(super) fn of(from: &Path, to: &Path) -> std::io::Result<Option<Park>> {
        Ok(stamp(from)?.map(|(len, at)| Park { from: from.to_path_buf(), to: to.to_path_buf(), len, at }))
    }
}

/// The moments go back to their names, each only when it is still that file. One whose old name has a newer moment stays
/// under Load. Err: one isn't certainly back, and the note of it has to stay.
pub(super) fn unpark(parks: &[Park]) -> Result<(), String> {
    let mut failed = None;
    for p in parks.iter().rev() {
        let back = match stamp(&p.to) {
            Ok(Some((len, at))) if len == p.len && at.abs_diff(p.at) <= 2 => match crate::fsutil::rename_no_replace(&p.to, &p.from) {
                Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => Err(e),
                _ => Ok(()),
            },
            // It never made way, or is back already.
            Ok(_) => Ok(()),
            Err(e) => Err(e),
        };
        if let Err(e) = back.and_then(|()| p.from.parent().map_or(Ok(()), crate::fsutil::sync_dir_checked)) {
            failed.get_or_insert(format!("{} isn't back in its place: {e}", p.from.display()));
        }
    }
    failed.map_or(Ok(()), Err)
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub(super) struct Op {
    pub(super) owner: String,
    /// The save that was there (None: none), and the one that comes, by their MD5.
    pub(super) from: Option<String>,
    pub(super) to: String,
    /// RomM's head when it was put in place.
    pub(super) base: Remote,
    /// What the book said both sides agreed on before.
    pub(super) prior: Option<(String, u64)>,
    pub(super) apart: bool,
    pub(super) at: u64,
    pub(super) files: Option<Files>,
    pub(super) parks: Vec<Park>,
    pub(super) placed: bool,
}

fn dir(data_dir: &Path) -> PathBuf {
    crate::romm::dir(data_dir).join(DIR)
}

pub(super) fn path(data_dir: &Path, rom_id: u64, place: &dyn Place) -> PathBuf {
    let save = place.files().map_or_else(|| place.name(), |f| f.save.to_string_lossy().into_owned());
    dir(data_dir).join(format!("{rom_id}-{}.json", &crate::md5::hex(save.as_bytes())[..16]))
}

/// The notes of game `rom_id`. Err: the folder can't be read.
fn all(data_dir: &Path, rom_id: u64) -> std::io::Result<Vec<PathBuf>> {
    let entries = match std::fs::read_dir(dir(data_dir)) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(e),
    };
    let mut found = Vec::new();
    for e in entries {
        let e = e?;
        if e.file_name().to_str().is_some_and(|n| n.ends_with(".json") && n.strip_prefix(&rom_id.to_string()).is_some_and(|r| r.starts_with('-'))) {
            found.push(e.path());
        }
    }
    Ok(found)
}

/// Whether a replacement of the game's save isn't finished. Can't say is yes.
pub(super) fn is_open(data_dir: &Path, rom_id: u64) -> bool {
    all(data_dir, rom_id).map_or(true, |f| !f.is_empty())
}

impl Op {
    /// What the shelf says of it.
    pub(super) fn said(&self) -> Outcome {
        if self.apart { Outcome::KeptTheirs { from: None } } else { Outcome::Fetched { from: None } }
    }

    pub(super) fn write(&self, path: &Path) -> Result<(), String> {
        write_sure(path, &serde_json::to_vec(self).map_err(|e| e.to_string())?)
    }
}

/// How far a replacement got.
#[derive(Debug)]
pub(super) enum Found {
    /// None was under way, or it never happened and is taken back.
    None,
    /// It can't be finished now (why): nothing is sent or replaced until it is.
    Open(String),
    /// The save's part is done and certain. The book's is next.
    Placed(Op),
    /// What lies there isn't what the note says: the player chooses.
    Unclear,
}

pub(super) fn done(path: &Path) {
    let _ = std::fs::remove_file(path);
    if let Some(d) = path.parent() {
        crate::fsutil::sync_dir(d);
    }
}

/// A note nobody can read any more is laid aside once the question it leaves is in the book.
pub(super) fn answered(path: &Path) {
    let readable = std::fs::read(path).is_ok_and(|b| serde_json::from_slice::<Op>(&b).is_ok());
    if readable || std::fs::rename(path, path.with_extension("bad")).is_err() {
        done(path);
    }
}

/// Finishes the save's part of the replacement noted at `path`, or takes it back. `read`: the save as it is now.
pub(super) fn settle(path: &Path, read: &dyn Fn() -> std::io::Result<Option<(Vec<u8>, u64)>>) -> Found {
    let load = || match std::fs::read(path) {
        Ok(b) => Ok(Some(serde_json::from_slice::<Op>(&b).ok())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.to_string()),
    };
    let files = match load() {
        Ok(None) => return Found::None,
        Ok(Some(None)) => return Found::Unclear,
        Ok(Some(Some(op))) => op.files,
        Err(e) => return Found::Open(e),
    };
    if let Some(root) = files.as_ref().and_then(|f| f.history.as_ref()) {
        match crate::save_history::pending_restore_paths(root) {
            Ok(None) => {}
            Ok(Some(_)) => return Found::Open("a save restore is waiting to finish".into()),
            Err(e) => return Found::Open(e),
        }
    }
    let _game = match files.as_ref().map(|f| hold_game(&f.base)).transpose() {
        Ok(lock) => lock,
        Err(e) => return Found::Open(e),
    };
    // Again under the lock: the one that wrote it may have gone on meanwhile.
    let mut op = match load() {
        Ok(None) => return Found::None,
        Ok(Some(None)) => return Found::Unclear,
        Ok(Some(Some(op))) => op,
        Err(e) => return Found::Open(e),
    };
    let now = match read() {
        Ok(now) => now.filter(|(b, _)| !is_blank(b)).map(|(b, _)| crate::md5::hex(&b)),
        Err(e) => return Found::Open(e.to_string()),
    };
    if now.as_ref() == Some(&op.to) {
        if let Some(f) = &op.files {
            let sure = std::fs::File::open(&f.save).and_then(|s| s.sync_all()).and_then(|()| f.save.parent().map_or(Ok(()), crate::fsutil::sync_dir_checked));
            if let Err(e) = sure {
                return Found::Open(e.to_string());
            }
            if !op.placed {
                set_file_time(&f.save, op.at);
            }
        }
        if !op.placed {
            op.placed = true;
            if let Err(e) = op.write(path) {
                return Found::Open(e);
            }
        }
        return Found::Placed(op);
    }
    if !op.placed && (now == op.from || now.is_none()) {
        if let Err(why) = unpark(&op.parks) {
            return Found::Open(why);
        }
        done(path);
        return Found::None;
    }
    // Placed and gone since: there is no save to lose, and the book still learns what both sides had.
    if op.placed && now != op.from {
        return Found::Placed(op);
    }
    Found::Unclear
}

/// Before the game starts: the save's part of what an ended program left. The book waits for the next sync.
pub(super) fn settle_before_start(data_dir: &Path, rom_id: u64) {
    for path in all(data_dir, rom_id).unwrap_or_default() {
        let op = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice::<Op>(&b).ok());
        if let Some(f) = op.and_then(|op| op.files) {
            if let Found::Open(why) = settle(&path, &|| read_file(&f.save)) {
                println!("romm: the save of game {rom_id} isn't finished yet: {why}");
            }
        }
    }
}
