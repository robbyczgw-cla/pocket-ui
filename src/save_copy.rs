//! Copies of the app's saves in a folder that outlives the app (Android; docs/user/android-mvp.md, "Saves copied").
//!
//! The saves live inside the app (`saves/<key>/`, `states/<key>/`) and Android removes them with it. After a game ends
//! (Save & quit, or the game closing) a copy of that game's files goes into `pocket-ui saves/` inside the folder the
//! player chose for their games, one folder per game, and after a new install the copies are found again. Android's
//! side only moves bytes (`SaveCopy.java`, a [`Store`]); every decision is here, so the gate tests it.
//!
//! - **Never while playing.** The files are copied after the game is over, in the background (the player leaves a note,
//!   [`mark_pending`]); the launcher does the rest.
//! - **Nothing newer is replaced by anything older.** Each game's copy carries a list (`copy.json`) of its files with
//!   time and SHA-256. A copy, a restore and the phone's own files are compared three ways with what this phone
//!   copied last time (the *base*, `copy-state.json`): a side that moved on alone wins; when both moved, or the base is
//!   unknown and the two differ, it is a conflict: nothing is overwritten and the game is named (`Report::conflicts`).
//!   A file is replaced only when it is different and its time is later than the one it replaces.
//! - **A half copy is never taken for a whole one.** Files go first, the list last; a restore checks every file against
//!   the list's size and hash and moves a game's files in only when all of them are right.
//! - **A game and its restore never overlap.** A restore moves a game's files in only while it holds that game's lock
//!   (`copy-busy/<key>`, [`lock_game`]); the player holds it from before the core loads until the game ends, and waits a
//!   moment for a restore that has it. A game that plays when its copy comes is left alone.
//! - **A restore that was cut is finished first.** Once all of a game's files are here and right, they are one step from
//!   [`READY`], and then only have to move in. Whoever takes the game's lock next does what is left of that before anything
//!   else, so no game starts with half of its files.
//! - **The last whole copy stays until the next one is whole.** A file the list names is never written over: a new version
//!   goes to the file's other place (`saves/x` or `alt/saves/x`, [`FileInfo::alt`]), the list is written twice
//!   ([`MANIFEST_NEXT`] first, then [`MANIFEST`]), and the place the old list named is removed only after that. A card
//!   pulled or the app killed at any step leaves the old copy or the new one readable, with no rename (which not every
//!   folder provider has).
//! - **Nothing fails silently.** No access, a folder that is gone or a failing write end in a [`Trouble`] the page says.

use crate::fsutil::owned::act;
use crate::save_import::{inventory, remove_empty_tree, EntryKind};
use crate::save_transfer::{files_under, in_psp_system, is_key, is_scrap, written_ms, Known, FOLDERS};
use std::collections::{BTreeMap, BTreeSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// The visible folder inside the player's chosen folder.
pub const FOLDER: &str = "pocket-ui saves";
/// A game's list of files, inside its folder.
pub const MANIFEST: &str = "copy.json";
/// The same list, written before [`MANIFEST`]: read when a kill cut [`MANIFEST`] while it was written.
pub const MANIFEST_NEXT: &str = "copy.next.json";
/// A file's other place in the game's folder.
pub const ALT: &str = "alt";
/// What this phone copied last time, under the app's data.
pub const INDEX: &str = "copy-state.json";
/// Restored games whose files are all here, and right, and are moving in: `copy-ready/<key>/saves|states/`.
pub const READY: &str = "copy-ready";
/// Notes left by the player: one empty file per game that ended, named by its key.
pub const PENDING: &str = "copy-pending";
/// 2 when a file is in its other place ([`FileInfo::alt`]): a pocket-ui that does not know `alt` would otherwise copy such
/// a list without it and name a place that is gone. For it a format-2 list is unreadable: it restores nothing from it and
/// writes its own whole copy (format 1) instead. A list with no file in its other place stays format 1.
const FORMAT: u32 = 2;
const MAX_DEPTH: usize = 8;

pub const NO_ACCESS: &str = "pocket-ui may not write into your folder. Choose the folder again and allow changes to copy your saves.";
pub const GONE: &str = "The folder for your saves' copies can't be reached. Is the card in, and the folder still there?";
pub const FAILED: &str = "Your saves could not be copied to your folder.";

/// Why copying or restoring did not work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Trouble {
    /// No permission to write (or read) the folder.
    NoAccess,
    /// The folder or the card is gone.
    Gone,
    Failed(String),
}

impl Trouble {
    /// A sentence for the player (English; the page translates it).
    pub fn sentence(&self) -> &'static str {
        match self {
            Trouble::NoAccess => NO_ACCESS,
            Trouble::Gone => GONE,
            Trouble::Failed(_) => FAILED,
        }
    }
}

/// The folder with the copies, as Android gives it (`SaveCopy.java`); in the tests a plain directory.
pub trait Store {
    /// The names of the folders inside `pocket-ui saves` (empty when there is none yet).
    fn games(&self) -> Result<Vec<String>, Trouble>;
    /// A game's list `name` ([`MANIFEST`] or [`MANIFEST_NEXT`]), or None when there is none.
    fn manifest(&self, dir: &str, name: &str) -> Result<Option<String>, Trouble>;
    /// Writes the bytes of `from` as `rel` (`saves/x.srm`) in the game's folder, replacing a file of that name.
    fn put(&self, dir: &str, rel: &str, from: &Path) -> Result<(), Trouble>;
    /// Writes the game's list `name` (last).
    fn put_manifest(&self, dir: &str, name: &str, text: &str) -> Result<(), Trouble>;
    /// Reads `rel` of the game into the file `to`.
    fn get(&self, dir: &str, rel: &str, to: &Path) -> Result<(), Trouble>;
    /// Removes the file or folder `rel` of the game; one that is not there is fine.
    fn remove(&self, dir: &str, rel: &str) -> Result<(), Trouble>;
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct FileInfo {
    /// Time of writing in Unix milliseconds.
    pub ms: u64,
    pub size: u64,
    pub sha: String,
    /// The bytes are in the file's other place, `alt/<name>`.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub alt: bool,
}

impl FileInfo {
    /// Where `rel`'s bytes are in the game's folder.
    fn place(&self, rel: &str) -> String {
        if self.alt {
            format!("{ALT}/{rel}")
        } else {
            rel.to_string()
        }
    }
}

/// A game's list in its folder.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct CopyManifest {
    pub format: u32,
    pub app: String,
    /// Unix seconds.
    pub made: u64,
    pub key: String,
    pub system: String,
    pub file: String,
    pub title: String,
    pub core: String,
    /// `saves/<name>` and `states/<name>` (the part below the game's key).
    pub files: BTreeMap<String, FileInfo>,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Synced {
    pub dir: String,
    pub files: BTreeMap<String, FileInfo>,
    /// This phone wrote `files` as copy.next.json and copy.json may not have followed yet.
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub unfinished: bool,
}

/// What this phone knows of its copies: per game what the folder held when both last agreed, and the games that differ.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Index {
    pub games: BTreeMap<String, Synced>,
    /// Key → name of the game, for the games whose phone files and copy differ.
    pub conflicts: BTreeMap<String, String>,
    /// Unix seconds of the last copy that went through.
    pub last: u64,
}

impl Index {
    pub fn load(data: &Path) -> Index {
        std::fs::read(data.join(INDEX)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
    }
    pub fn save(&self, data: &Path) -> std::io::Result<()> {
        crate::fsutil::write_atomic(&data.join(INDEX), &serde_json::to_vec_pretty(self).unwrap_or_default())
    }
}

/// What a run did. `log` lines are for logcat: every conflict and refused overwrite is among them.
#[derive(Debug, Default)]
pub struct Report {
    pub copied_games: usize,
    pub copied_files: usize,
    pub bytes: u64,
    pub restored_games: usize,
    /// Games whose phone files and copy differ: named, nothing overwritten.
    pub conflicts: Vec<String>,
    /// Games whose copy is newer than the phone's files (another phone wrote it); nothing was overwritten.
    pub copy_newer: Vec<String>,
    /// Copies in the folder that no game here fits, or that could not be read or are incomplete.
    pub unmatched: usize,
    pub unreadable: usize,
    pub failed: usize,
    /// Copies not brought back because their game was playing (the launcher looks again later).
    pub busy: usize,
    pub trouble: Option<Trouble>,
    pub log: Vec<String>,
}

impl Report {
    /// Adds what `other` did.
    pub fn merge(&mut self, other: Report) {
        self.copied_games += other.copied_games;
        self.copied_files += other.copied_files;
        self.bytes += other.bytes;
        self.restored_games += other.restored_games;
        for name in other.conflicts {
            if !self.conflicts.contains(&name) {
                self.conflicts.push(name);
            }
        }
        self.copy_newer.extend(other.copy_newer);
        self.unmatched += other.unmatched;
        self.unreadable += other.unreadable;
        self.failed += other.failed;
        self.busy += other.busy;
        self.trouble = self.trouble.take().or(other.trouble);
        self.log.extend(other.log);
    }
    /// What to say to the player when a run ends; None when there is nothing to say (everything was already in place).
    pub fn sentence(&self) -> Option<String> {
        if let Some(trouble) = &self.trouble {
            return Some(trouble.sentence().to_string());
        }
        let mut lines = Vec::new();
        match self.restored_games {
            0 => {}
            1 => lines.push("1 game has its saves back from your folder.".to_string()),
            n => lines.push(format!("{n} games have their saves back from your folder.")),
        }
        match self.copied_games {
            0 => {}
            1 => lines.push("Copied the saves of 1 game to your folder.".to_string()),
            n => lines.push(format!("Copied the saves of {n} games to your folder.")),
        }
        match self.conflicts.len() {
            0 => {}
            1 => lines.push("1 game's saves differ from the copy in your folder. Nothing was overwritten.".to_string()),
            n => lines.push(format!("{n} games' saves differ from the copies in your folder. Nothing was overwritten.")),
        }
        if self.failed > 0 {
            lines.push(FAILED.to_string());
        }
        (!lines.is_empty()).then(|| lines.join("\n"))
    }
}

// ---- Names ---------------------------------------------------------------------------------------------------------

/// The game's folder: its name for people, and its key to find it again.
pub fn dir_name(key: &str, title: &str) -> String {
    let clean: String = title.chars().map(|c| if c.is_control() || "/\\:*?\"<>|[]".contains(c) { '_' } else { c }).collect();
    let clean: String = clean.trim().trim_matches('.').chars().take(60).collect();
    let clean = clean.trim();
    format!("{} [{key}]", if clean.is_empty() { "Game" } else { clean })
}

/// The key a folder's name ends with.
pub fn key_of_dir(dir: &str) -> Option<&str> {
    let inner = dir.strip_suffix(']')?;
    let key = inner.get(inner.len().checked_sub(16)?..)?;
    (is_key(key) && inner[..inner.len() - 16].ends_with(" [")).then_some(key)
}

/// `saves/a.srm`: plain names, one of the two folders, nothing outside.
fn valid_rel(rel: &str) -> bool {
    if rel.len() > 512 || rel.contains(['\\', '\0']) {
        return false;
    }
    let mut parts = rel.split('/');
    let first = parts.next().unwrap_or("");
    let rest: Vec<&str> = parts.collect();
    FOLDERS.contains(&first) && !rest.is_empty() && rest.len() < MAX_DEPTH && rest.iter().all(|p| !p.is_empty() && *p != "." && *p != ".." && !is_scrap(p))
}

// ---- The phone's files ---------------------------------------------------------------------------------------------

fn sha256(path: &Path) -> std::io::Result<String> {
    use sha2::{Digest, Sha256};
    let mut file = std::fs::File::open(path)?;
    let mut hash = Sha256::new();
    let mut buffer = vec![0u8; 1 << 16];
    loop {
        let n = file.read(&mut buffer)?;
        if n == 0 {
            break;
        }
        hash.update(&buffer[..n]);
    }
    Ok(hash.finalize().iter().map(|b| format!("{b:02x}")).collect())
}

/// A game's files here by the names the copy uses (`saves/x`), with their time, size and path.
fn local_files(data: &Path, key: &str) -> BTreeMap<String, (FileInfo, PathBuf)> {
    let mut found = BTreeMap::new();
    for folder in FOLDERS {
        let mut all = Vec::new();
        files_under(&data.join(folder).join(key), &mut Vec::new(), &mut all);
        for (parts, path) in all {
            let size = std::fs::metadata(&path).map_or(0, |m| m.len());
            found.insert(format!("{folder}/{}", parts.join("/")), (FileInfo { ms: written_ms(&path), size, sha: String::new(), alt: false }, path));
        }
    }
    found
}

/// [`local_files`] with the hashes: a file whose time and size are those of the base keeps the base's hash unread.
fn local_infos(data: &Path, key: &str, base: Option<&BTreeMap<String, FileInfo>>) -> BTreeMap<String, (FileInfo, PathBuf)> {
    let mut files = local_files(data, key);
    files.retain(|rel, (info, path)| {
        if let Some(same) = base.and_then(|b| b.get(rel)).filter(|f| f.ms == info.ms && f.size == info.size) {
            info.sha = same.sha.clone();
            return true;
        }
        match sha256(path) {
            Ok(sha) => {
                info.sha = sha;
                true
            }
            Err(_) => false, // vanished or unreadable meanwhile: not part of this copy
        }
    });
    files
}

/// Which games have files here.
pub fn keys_with_files(data: &Path) -> BTreeSet<String> {
    let mut keys = BTreeSet::new();
    for folder in FOLDERS {
        let Ok(read) = std::fs::read_dir(data.join(folder)) else { continue };
        for entry in read.flatten() {
            let Some(key) = entry.file_name().to_str().map(str::to_string) else { continue };
            if is_key(&key) && !local_files(data, &key).is_empty() {
                keys.insert(key);
            }
        }
    }
    keys
}

/// Removes a folder and what is in it; a folder that is not there is fine.
fn remove_tree(path: &Path) -> std::io::Result<()> {
    match std::fs::remove_dir_all(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
        _ => Ok(()),
    }
}

/// Leaves the note that a game has ended and its files are whole (the player; also when the folder is not there). A note
/// that can't be written is not lost for good: the start looks at the files' times as well (`stale`).
pub fn mark_pending(data: &Path, key: &str) -> std::io::Result<()> {
    if !is_key(key) {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a game's key"));
    }
    let dir = data.join(PENDING);
    std::fs::create_dir_all(&dir)?;
    std::fs::write(dir.join(key), b"")
}

/// The games with a note.
pub fn pending(data: &Path) -> Vec<String> {
    let Ok(read) = std::fs::read_dir(data.join(PENDING)) else { return Vec::new() };
    let mut keys: Vec<String> = read.flatten().filter_map(|e| e.file_name().to_str().map(str::to_string)).filter(|k| is_key(k)).collect();
    keys.sort();
    keys
}

/// Takes the notes away once their games are copied (a note that arrived meanwhile stays: it is rewritten).
pub fn clear_pending(data: &Path, keys: &[String]) -> std::io::Result<()> {
    for key in keys.iter().filter(|k| is_key(k)) {
        match std::fs::remove_file(data.join(PENDING).join(key)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e),
            _ => {}
        }
    }
    Ok(())
}

/// Games whose files here are not what this phone last copied (or never were): the start's look, from the files' times
/// alone, with no access to the folder.
pub fn stale(data: &Path) -> Vec<String> {
    let index = Index::load(data);
    keys_with_files(data)
        .into_iter()
        .filter(|key| {
            let local = local_files(data, key);
            match index.games.get(key) {
                None => true,
                Some(synced) => local.iter().any(|(rel, (info, _))| synced.files.get(rel).is_none_or(|f| f.ms != info.ms || f.size != info.size)),
            }
        })
        .collect()
}

// ---- Copying -------------------------------------------------------------------------------------------------------

#[derive(Debug, PartialEq, Eq)]
enum Outcome {
    Nothing,
    InSync,
    Copied,
    Conflict,
    CopyNewer,
}

fn same_sha(a: &BTreeMap<String, FileInfo>, b: &BTreeMap<String, FileInfo>) -> bool {
    a.len() == b.len() && a.iter().all(|(rel, f)| b.get(rel).is_some_and(|g| g.sha == f.sha))
}

/// What a game's folder says about its copy.
enum Listed {
    /// Neither list: not one of ours.
    Nothing,
    /// A list is there but neither can be read (or one from a newer pocket-ui).
    Unreadable,
    Whole(CopyManifest, From),
}

/// Which of the two lists a [`Listed::Whole`] came from.
enum From {
    /// copy.json (its text).
    Main(String),
    /// copy.next.json, copy.json missing or cut: a copy writes copy.json whole again from this text first. Then what copy.json
    /// held when it was read (None: there was none), for [`repair_main`].
    Next(String, Option<String>),
    /// copy.next.json, copy.json there but not readable just now: read only, nothing written this time.
    NextOnly(Trouble),
}

/// copy.json; copy.next.json only when copy.json is missing or cut (written in that order, one of them is whole).
fn read_list(store: &dyn Store, dir: &str) -> Result<Listed, Trouble> {
    // copy.json listed but not readable (a cut file the provider won't open) falls back like a cut one.
    let (main, main_trouble) = match store.manifest(dir, MANIFEST) {
        Ok(text) => (text, None),
        Err(Trouble::Failed(why)) => (None, Some(Trouble::Failed(why))),
        Err(trouble) => return Err(trouble),
    };
    if let Some(manifest) = main.as_deref().and_then(parse_manifest) {
        return Ok(Listed::Whole(manifest, From::Main(main.unwrap_or_default())));
    }
    let next = match store.manifest(dir, MANIFEST_NEXT) {
        Ok(next) => next,
        Err(trouble) => return Err(main_trouble.unwrap_or(trouble)),
    };
    Ok(match next {
        Some(text) => match (parse_manifest(&text), main_trouble) {
            (Some(manifest), Some(trouble)) => Listed::Whole(manifest, From::NextOnly(trouble)),
            (Some(manifest), None) => Listed::Whole(manifest, From::Next(text, main.clone())),
            (None, Some(trouble)) => return Err(trouble),
            (None, None) => Listed::Unreadable,
        },
        None => match main_trouble {
            Some(trouble) => return Err(trouble),
            None if main.is_some() => Listed::Unreadable,
            None => Listed::Nothing,
        },
    })
}

/// Writes `text` as copy.json over the list this copy read there (`seen`; None: there was none), when copy.json still is
/// that: a repair is decided on what was read, and a list another phone published since (two phones on one cloud folder)
/// is never written over by it. Checked first, then written, as a publish is (`changed_by_another`); a changed one is a
/// trouble, tried again next time. Before, the repair wrote without looking again (save safety 0.9, small items).
fn repair_main(store: &dyn Store, dir: &str, seen: Option<&str>, text: &str) -> Result<(), Trouble> {
    if store.manifest(dir, MANIFEST)?.as_deref() != seen {
        return Err(Trouble::Failed(format!("{MANIFEST} changed before it was repaired")));
    }
    store.put_manifest(dir, MANIFEST, text)
}

fn parse_manifest(text: &str) -> Option<CopyManifest> {
    let manifest: CopyManifest = serde_json::from_str(text).ok()?;
    (manifest.app == "pocket-ui" && manifest.format >= 1 && manifest.format <= FORMAT).then_some(manifest)
}

fn name_of(known: Option<&Known>, key: &str) -> String {
    known.map_or_else(|| key.to_string(), |k| if k.title.is_empty() { k.file.clone() } else { k.title.clone() })
}

#[allow(clippy::too_many_arguments)]
fn copy_game(
    data: &Path,
    index: &mut Index,
    key: &str,
    known: Option<&Known>,
    listing: &[String],
    store: &dyn Store,
    now: u64,
    report: &mut Report,
) -> Result<Outcome, Trouble> {
    let base = index.games.get(key).map(|s| s.files.clone());
    let local = local_infos(data, key, base.as_ref());
    if local.is_empty() {
        return Ok(Outcome::Nothing);
    }
    let name = name_of(known, key);
    let dir = listing.iter().find(|d| key_of_dir(d) == Some(key)).cloned().unwrap_or_else(|| dir_name(key, &name));
    let mut from_main = false;
    let mut main_text = String::new();
    // What copy.json says now (None: there is none), when known: it must still say so just before this copy publishes.
    let mut seen_main: Option<Option<String>> = Some(None);
    let remote: Option<CopyManifest> = if listing.contains(&dir) {
        match read_list(store, &dir)? {
            Listed::Whole(manifest, From::Main(text)) => {
                // copy.next.json is whole and names what this phone copied last, but copy.json is older: this phone's own
                // publish was cut between the two lists. It is finished, not taken for another phone's copy.
                let ours = index.games.get(key).is_some_and(|s| s.unfinished) && base.as_ref().is_some_and(|b| !same_sha(b, &manifest.files));
                match ours.then(|| store.manifest(&dir, MANIFEST_NEXT).ok().flatten()).flatten() {
                    Some(next) if parse_manifest(&next).is_some_and(|n| base.as_ref().is_some_and(|b| same_sha(b, &n.files))) => {
                        repair_main(store, &dir, Some(text.as_str()), &next)?;
                        report.log.push(format!("save copy: the list of {dir} was not finished; written again from {MANIFEST_NEXT}"));
                        main_text = next.clone();
                        from_main = true;
                        seen_main = Some(Some(next.clone()));
                        parse_manifest(&next)
                    }
                    _ => {
                        seen_main = Some(Some(text.clone()));
                        main_text = text;
                        from_main = true;
                        Some(manifest)
                    }
                }
            }
            // copy.json may well be whole: never written over from the other list on a read that failed.
            Listed::Whole(_, From::NextOnly(trouble)) => return Err(trouble),
            Listed::Whole(manifest, From::Next(text, main)) => {
                // A kill cut copy.json while it was written; copy.next.json is whole. Whole again before anything moves.
                repair_main(store, &dir, main.as_deref(), &text)?;
                report.log.push(format!("save copy: the list of {dir} was cut; written again from {MANIFEST_NEXT}"));
                seen_main = Some(Some(text));
                Some(manifest)
            }
            Listed::Unreadable => {
                seen_main = None;
                report.unreadable += 1;
                report.log.push(format!("save copy: the list of {dir} can't be read; it is written again"));
                None
            }
            Listed::Nothing => None,
        }
    } else {
        None
    };
    let local_sha: BTreeMap<String, FileInfo> = local.iter().map(|(rel, (info, _))| (rel.clone(), info.clone())).collect();
    let mut manifest = remote.clone().unwrap_or_default();
    let mut to_put: Vec<&String> = local.keys().collect();
    if let Some(remote) = &remote {
        let equal = local_sha.iter().all(|(rel, f)| remote.files.get(rel).is_some_and(|r| r.sha == f.sha));
        if equal {
            index.games.insert(key.to_string(), Synced { dir, files: remote.files.clone(), unfinished: false });
            index.conflicts.remove(key);
            return Ok(Outcome::InSync);
        }
        let remote_unchanged = base.as_ref().is_some_and(|b| same_sha(b, &remote.files));
        let local_unchanged = base.as_ref().is_some_and(|b| local_sha.iter().all(|(rel, f)| b.get(rel).is_some_and(|x| x.sha == f.sha)));
        if !remote_unchanged {
            if local_unchanged {
                report.log.push(format!("save copy: the copy of {name} ({dir}) is newer than this phone's files; nothing overwritten"));
                return Ok(Outcome::CopyNewer);
            }
            report.log.push(format!("save copy: conflict for {name} ({dir}): phone and copy both differ from the last agreed state; nothing overwritten"));
            index.conflicts.insert(key.to_string(), name);
            return Ok(Outcome::Conflict);
        }
        // The copy is as this phone left it: what changed here goes over, but never a file older than the one it replaces.
        to_put.retain(|rel| remote.files.get(*rel).is_none_or(|r| r.sha != local[*rel].0.sha));
        if let Some(rel) = to_put.iter().find(|rel| remote.files.get(**rel).is_some_and(|r| local[**rel].0.ms <= r.ms)) {
            report.log.push(format!(
                "save copy: conflict for {name} ({dir}): {rel} on the phone is not newer than the copy's; nothing overwritten"
            ));
            index.conflicts.insert(key.to_string(), name);
            return Ok(Outcome::Conflict);
        }
    }
    // A copy.next.json left by a refresh cut before copy.json may name the places written now: it goes first, so the
    // only fallback list there is never one whose files are being replaced.
    if from_main && !to_put.is_empty() {
        // Made the same as copy.json (no delete needed, which not every folder allows); not read again when it is.
        if store.manifest(&dir, MANIFEST_NEXT).ok().flatten().as_deref() != Some(main_text.as_str()) {
            store.put_manifest(&dir, MANIFEST_NEXT, &main_text)?;
        }
    }
    // Files first, each into the place the folder's list does not name, then the list (twice), then the old places go.
    let mut first_trouble: Option<Trouble> = None;
    let mut put = 0usize;
    let mut wrote: Vec<String> = Vec::new();
    for rel in to_put {
        let (info, path) = &local[rel];
        let info = &FileInfo { alt: remote.as_ref().and_then(|r| r.files.get(rel)).is_some_and(|r| !r.alt), ..info.clone() };
        match store.put(&dir, &info.place(rel), path) {
            Ok(()) => {
                // A file that changed while it was copied is not the one the list would describe: next time.
                if written_ms(path) != info.ms || std::fs::metadata(path).map_or(0, |m| m.len()) != info.size {
                    report.log.push(format!("save copy: {rel} changed while it was copied; it follows next time"));
                    first_trouble = Some(Trouble::Failed("changed while it was copied".into()));
                    break;
                }
                manifest.files.insert(rel.clone(), info.clone());
                wrote.push(rel.clone());
                put += 1;
                report.copied_files += 1;
                report.bytes += info.size;
            }
            Err(trouble) => {
                report.log.push(format!("save copy: {rel} of {name} not written: {trouble:?}"));
                first_trouble = Some(trouble);
                break;
            }
        }
    }
    // All of a game's changed files or none: a list naming a new battery save beside an old moment is no copy of anything.
    if let Some(trouble) = first_trouble {
        return Err(trouble);
    }
    // Another device with the same copy may have written the same places or published its own list meanwhile (two
    // phones on one cloud folder): this list is published only for bytes that are still this
    // phone's and over the list this copy started from. Otherwise it is a conflict and nothing is published or removed.
    if put > 0 {
        if let Some(why) = changed_by_another(data, store, &dir, &manifest, &wrote, seen_main.as_ref())? {
            report.log.push(format!("save copy: conflict for {name} ({dir}): {why}; nothing published"));
            index.conflicts.insert(key.to_string(), name);
            return Ok(Outcome::Conflict);
        }
    }
    if put > 0 {
        manifest.format = if manifest.files.values().any(|f| f.alt) { FORMAT } else { 1 };
        manifest.app = "pocket-ui".into();
        manifest.made = now;
        manifest.key = key.to_string();
        if let Some(k) = known {
            manifest.system = k.system.clone();
            manifest.file = k.file.clone();
            manifest.title = k.title.clone();
            manifest.core = k.core.clone();
        }
        let text = serde_json::to_string_pretty(&manifest).unwrap_or_default();
        // copy.next.json first: while copy.json is rewritten, a kill leaves this one whole. From then on it is this
        // phone's copy (the base), also when copy.json is not written now: the next run finishes it.
        store.put_manifest(&dir, MANIFEST_NEXT, &text)?;
        index.games.insert(key.to_string(), Synced { dir: dir.clone(), files: manifest.files.clone(), unfinished: true });
        index.conflicts.remove(key);
        if let Err(e) = index.save(data) {
            report.log.push(format!("save copy: the state could not be kept: {e}"));
        }
        store.put_manifest(&dir, MANIFEST, &text)?;
        if let Some(synced) = index.games.get_mut(key) {
            synced.unfinished = false;
        }
        report.copied_games += 1;
        // Only now the places the old list named and the new one does not.
        if let Some(remote) = &remote {
            let mut gone: Vec<String> = remote
                .files
                .iter()
                .filter(|(rel, old)| manifest.files.get(*rel).is_some_and(|new| new.alt != old.alt))
                .map(|(rel, old)| old.place(rel))
                .collect();
            if !manifest.files.values().any(|f| f.alt) && gone.iter().any(|p| p.starts_with(&format!("{ALT}/"))) {
                gone.retain(|p| !p.starts_with(&format!("{ALT}/")));
                gone.push(ALT.to_string());
            }
            for place in gone {
                if let Err(trouble) = store.remove(&dir, &place) {
                    report.log.push(format!("save copy: the old {place} of {name} stays: {trouble:?}"));
                }
            }
        }
    }
    if put == 0 {
        return Err(Trouble::Failed("changed while it was copied".into()));
    }
    Ok(Outcome::Copied)
}

/// Why this copy's files or list are no longer the folder's, or None. `seen_main`: copy.json as this copy read it
/// (None: not known, not checked). A read that fails is a trouble (tried again next time), not a conflict: only other
/// bytes or another list are.
fn changed_by_another(
    data: &Path,
    store: &dyn Store,
    dir: &str,
    manifest: &CopyManifest,
    wrote: &[String],
    seen_main: Option<&Option<String>>,
) -> Result<Option<String>, Trouble> {
    let check = data.join("copy-check.part");
    for rel in wrote {
        let Some(info) = manifest.files.get(rel) else { continue };
        let read = store.get(dir, &info.place(rel), &check).and_then(|()| sha256(&check).map_err(|e| Trouble::Failed(e.to_string())));
        let _ = std::fs::remove_file(&check);
        if read? != info.sha {
            return Ok(Some(format!("{rel} in the folder is not what this phone wrote")));
        }
    }
    if let Some(seen) = seen_main {
        if store.manifest(dir, MANIFEST)?.as_ref() != seen.as_ref() {
            return Ok(Some(format!("{MANIFEST} changed while this phone copied")));
        }
    }
    Ok(None)
}

/// Copies the games in `keys` (all that have files when None). `now` is Unix seconds. A trouble with the folder itself
/// ends the run (`Report::trouble`); one game's failed write only counts.
pub fn copy_games(data: &Path, known: &[Known], keys: Option<&[String]>, store: &dyn Store, now: u64) -> Report {
    let mut report = Report::default();
    let mut index = Index::load(data);
    let listing = match store.games() {
        Ok(listing) => listing,
        Err(trouble) => {
            report.trouble = Some(trouble);
            return report;
        }
    };
    finish_restores(data, &mut report.log);
    let keys: Vec<String> = keys.map_or_else(|| keys_with_files(data).into_iter().collect(), <[String]>::to_vec);
    for key in keys.iter().filter(|k| is_key(k)) {
        let entry = known.iter().find(|k| &k.key == key);
        if is_ready(data, key).unwrap_or(true) {
            report.log.push(format!("save copy: {} doesn't have all of its saves back yet; not copied", name_of(entry, key)));
            report.failed += 1;
            continue;
        }
        match copy_game(data, &mut index, key, entry, &listing, store, now, &mut report) {
            Ok(Outcome::Conflict) => report.conflicts.push(name_of(entry, key)),
            Ok(Outcome::CopyNewer) => report.copy_newer.push(name_of(entry, key)),
            Ok(_) => {}
            Err(Trouble::Failed(why)) => {
                report.log.push(format!("save copy: {key}: {why}"));
                report.failed += 1;
            }
            Err(trouble) => {
                report.trouble = Some(trouble);
                break;
            }
        }
    }
    if report.trouble.is_none() && report.failed == 0 {
        index.last = now;
    }
    if let Err(e) = index.save(data) {
        report.log.push(format!("save copy: the state could not be kept: {e}"));
    }
    report
}

// ---- One game at a time -------------------------------------------------------------------------------------------

/// The folder of the games' locks in the app's data: `copy-busy/<key>`.
pub const BUSY: &str = "copy-busy";

/// What the player says when a restore of its game held the lock for longer than it waits.
pub const RESTORE_RUNNING: &str = "Your saves for this game are still coming back from your folder. Try again in a moment.";

/// What pocket-core says when somebody was at the game's moments for longer than its start waits.
pub const SAVES_IN_USE: &str = "This game's saves are still in use. Try again in a moment.";

/// A game's lock while it plays or its saves come back: an advisory `flock` on `copy-busy/<key>`, so it works across the
/// launcher's and the player's processes and goes with a process that dies (no stale lock).
#[derive(Debug)]
pub struct GameLock {
    key: String,
    _file: crate::fsutil::FlockGuard,
}

impl GameLock {
    /// Whose it is.
    pub fn key(&self) -> &str {
        &self.key
    }
}

/// The lock of `key` if nobody holds it now; `Ok(None)` while a game plays or its restore runs. An error that is an
/// [`ImportPending`](crate::save_import::ImportPending): an import isn't finished with the game. The lock is free again
/// then, so the one that finishes it gets it.
pub fn try_lock_game(data: &Path, key: &str) -> std::io::Result<Option<GameLock>> {
    let Some(lock) = flock_game(data, key)? else { return Ok(None) };
    // Only with the lock: an import takes it before it writes its journal, so the answer stays true.
    match crate::save_import::waiting(data, key) {
        Some(pending) => Err(std::io::Error::other(pending)),
        None => Ok(Some(lock)),
    }
}

/// The lock alone, once a restore that was cut is finished. Only an import may have it past its own journal (`save_import::lock_for_import`).
pub(crate) fn flock_game(data: &Path, key: &str) -> std::io::Result<Option<GameLock>> {
    if !is_key(key) {
        return Err(std::io::Error::new(std::io::ErrorKind::InvalidInput, "not a game key"));
    }
    let dir = data.join(BUSY);
    std::fs::create_dir_all(&dir)?;
    let file = std::fs::File::options().create(true).truncate(false).write(true).open(dir.join(key))?;
    let Some(file) = crate::fsutil::FlockGuard::try_lock(file)? else { return Ok(None) };
    let lock = GameLock { key: key.to_string(), _file: file };
    move_in(data, &lock.key)?;
    Ok(Some(lock))
}

/// The lock of `key`, waiting up to `wait` for a restore that holds it; `Ok(None)` when it is still held then. An error
/// (no file handle free, say) is tried again within the wait; the last one is returned.
pub fn lock_game(data: &Path, key: &str, wait: std::time::Duration) -> std::io::Result<Option<GameLock>> {
    let until = std::time::Instant::now() + wait;
    loop {
        let tried = try_lock_game(data, key);
        if let Ok(Some(lock)) = tried {
            return Ok(Some(lock));
        }
        // Waiting ends no import: it has to be finished, or the player asked.
        let pending = tried.as_ref().is_err_and(|e| crate::save_import::ImportPending::of(e).is_some());
        if pending || std::time::Instant::now() >= until {
            return tried;
        }
        std::thread::sleep(std::time::Duration::from_millis(50));
    }
}

// ---- Restoring -----------------------------------------------------------------------------------------------------

/// The key a copy's game has here: its own when the library has it, else the one game of the same console, file and core.
fn target_key(manifest: &CopyManifest, known: &[Known], claimed: &BTreeSet<String>) -> Option<String> {
    if known.iter().any(|k| k.key == manifest.key) {
        return Some(manifest.key.clone());
    }
    if manifest.system.is_empty() || manifest.file.is_empty() {
        return None;
    }
    let fits: Vec<&Known> = known.iter().filter(|k| k.system == manifest.system && k.file == manifest.file && k.core == manifest.core).collect();
    match fits.as_slice() {
        [one] if !claimed.contains(&one.key) => Some(one.key.clone()),
        _ => None,
    }
}

/// Moves what is in the folder `from` into `to`, each folder as a whole where `to` has none of its name. A file that is there
/// is never replaced. False: one with other content was.
fn move_beside(from: &Path, to: &Path) -> std::io::Result<bool> {
    let mut whole = true;
    for entry in std::fs::read_dir(from)? {
        let (entry, is_dir) = entry.and_then(|e| Ok((e.path(), e.file_type()?.is_dir())))?;
        let place = to.join(entry.file_name().unwrap_or_default());
        // A folder never replaces anything but an empty one.
        let moved = act("move_in", &place, || if is_dir { std::fs::rename(&entry, &place) } else { crate::fsutil::rename_no_replace(&entry, &place) });
        let Err(e) = moved else { continue };
        let there = std::fs::symlink_metadata(&place);
        whole &= match there {
            Ok(there) if is_dir && there.is_dir() => move_beside(&entry, &place)?,
            Ok(there) if e.kind() == std::io::ErrorKind::AlreadyExists || is_dir => there.is_file() && !is_dir && sha256(&place)? == sha256(&entry)?,
            _ => return Err(e),
        };
    }
    Ok(whole)
}

/// None: there is nothing. Any other error is no answer: what may lie there has to stay.
fn if_there(meta: std::io::Result<std::fs::Metadata>) -> std::io::Result<Option<std::fs::Metadata>> {
    match meta {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        other => other.map(Some),
    }
}

/// Whether a restore of this game was cut while its files moved in.
fn is_ready(data: &Path, key: &str) -> std::io::Result<bool> {
    if_there(std::fs::symlink_metadata(data.join(READY).join(key))).map(|there| there.is_some())
}

/// Moves in what a restore has ready for this game, also what is left of one that was cut. Only with the game's lock.
/// False: the phone has another file under one of the names. That stays, and the restore's is still in the copy.
fn move_in(data: &Path, key: &str) -> std::io::Result<bool> {
    if !is_ready(data, key)? {
        return Ok(true);
    }
    let ready = data.join(READY).join(key);
    let mut whole = true;
    for folder in FOLDERS {
        let (from, to) = (ready.join(folder), data.join(folder).join(key));
        if if_there(std::fs::metadata(&from))?.is_some_and(|there| there.is_dir()) {
            std::fs::create_dir_all(&to)?;
            whole &= move_beside(&from, &to)?;
        }
    }
    if !whole {
        eprintln!("save copy: {key} has files of its own beside the restored ones");
    }
    // The moves are on the disk before the last trace of them goes.
    crate::fsutil::flush_all();
    remove_tree(&ready)?;
    Ok(whole)
}

/// Finishes the restores that were cut. A game that is in use, or whose files can't move now, stays as it is.
fn finish_restores(data: &Path, log: &mut Vec<String>) {
    let Ok(read) = std::fs::read_dir(data.join(READY)) else { return };
    for key in read.flatten().filter_map(|e| e.file_name().into_string().ok()).filter(|k| is_key(k)) {
        if let Err(e) = try_lock_game(data, &key) {
            log.push(format!("save copy: the restore of {key} isn't finished: {e}"));
        }
    }
}

fn bring_back(data: &Path, store: &dyn Store, dir: &str, target: &str, manifest: &CopyManifest) -> Result<(), Trouble> {
    let part = data.join("copy-restore.part");
    remove_tree(&part).map_err(|e| Trouble::Failed(e.to_string()))?;
    let result = (|| {
        for (rel, info) in &manifest.files {
            let to = part.join(rel);
            std::fs::create_dir_all(to.parent().unwrap_or(&part)).map_err(|e| Trouble::Failed(e.to_string()))?;
            store.get(dir, &info.place(rel), &to)?;
            let size = std::fs::metadata(&to).map_or(u64::MAX, |m| m.len());
            if size != info.size || sha256(&to).ok().as_deref() != Some(info.sha.as_str()) {
                return Err(Trouble::Failed(format!("{rel} of the copy is not whole")));
            }
            if let Ok(file) = std::fs::File::options().write(true).open(&to) {
                let _ = file.set_modified(UNIX_EPOCH + std::time::Duration::from_millis(info.ms));
            }
        }
        let failed = |e: std::io::Error| Trouble::Failed(e.to_string());
        let comes: Vec<_> = FOLDERS.into_iter().filter(|f| part.join(f).is_dir()).collect();
        // Only empty folders are here (a start makes them), or a PSP's own fonts and textures: no other file of the phone's
        // is replaced, whatever its name. All of them are looked at before the first one moves in, and one that can't be read
        // is not an empty one.
        let mut stays = BTreeSet::new();
        for folder in &comes {
            for e in inventory(&data.join(folder).join(target)).map_err(failed)?.iter().filter(|e| e.kind != EntryKind::Folder) {
                if !e.path.to_str().is_some_and(in_psp_system) {
                    return Err(Trouble::Failed("the phone has files for this game now".into()));
                }
                stays.insert(*folder);
            }
        }
        for folder in &comes {
            if !remove_empty_tree(&data.join(folder).join(target)).map_err(failed)? && !stays.contains(folder) {
                return Err(Trouble::Failed("the phone has files for this game now".into()));
            }
        }
        // From one step to the next the restore is decided: nothing of it is at its place before, and all of it gets there after.
        let ready = data.join(READY).join(target);
        std::fs::create_dir_all(data.join(READY)).map_err(failed)?;
        crate::fsutil::flush_all();
        act("ready", &ready, || std::fs::rename(&part, &ready)).map_err(failed)?;
        if !move_in(data, target).map_err(failed)? {
            return Err(Trouble::Failed("the phone has files for this game now".into()));
        }
        Ok(())
    })();
    // What is left of a refused game is removed at the next start of a restore too.
    if let Err(e) = remove_tree(&part) {
        eprintln!("save copy: {} not removed: {e}", part.display());
    }
    result
}

/// Looks for copies in the folder and brings back the games that have no saves here. A game that has some is left
/// alone: the same files are in sync, different ones are a conflict. `now` is Unix seconds.
pub fn restore(data: &Path, known: &[Known], store: &dyn Store, now: u64) -> Report {
    let mut report = Report::default();
    let mut index = Index::load(data);
    let listing = match store.games() {
        Ok(listing) => listing,
        Err(trouble) => {
            report.trouble = Some(trouble);
            return report;
        }
    };
    finish_restores(data, &mut report.log);
    let mut claimed = BTreeSet::new();
    for dir in &listing {
        // A game this phone has played and copied before has its copy pass: no need to read its list at every start.
        if let Some(key) = key_of_dir(dir) {
            if index.games.get(key).is_some_and(|s| &s.dir == dir) && known.iter().any(|k| k.key == key) && is_ready(data, key).is_ok_and(|ready| !ready) && !local_files(data, key).is_empty() {
                claimed.insert(key.to_string());
                continue;
            }
        }
        let listed = match read_list(store, dir) {
            Ok(Listed::Whole(manifest, _)) => Some(manifest),
            Ok(Listed::Unreadable) => None,
            Ok(Listed::Nothing) => continue, // not one of ours
            Err(Trouble::Failed(why)) => {
                report.log.push(format!("save copy: {dir}: list not read: {why}"));
                report.unreadable += 1;
                continue;
            }
            Err(trouble) => {
                report.trouble = Some(trouble);
                break;
            }
        };
        let Some(mut manifest) = listed.filter(|m| is_key(&m.key)) else {
            report.log.push(format!("save copy: the list of {dir} is not readable or is from a newer pocket-ui"));
            report.unreadable += 1;
            continue;
        };
        // Fonts of a PSP's NAND, which an older version copied, stay in the copy. They are no reason to refuse it.
        let system = |rel: &str| rel.split_once('/').is_some_and(|(folder, below)| FOLDERS.contains(&folder) && in_psp_system(below));
        let (fonts, saves): (BTreeMap<_, _>, BTreeMap<_, _>) = std::mem::take(&mut manifest.files).into_iter().partition(|(rel, _)| system(rel));
        manifest.files = saves;
        if manifest.files.is_empty() && !fonts.is_empty() {
            continue;
        }
        if let Some(rel) = manifest.files.keys().find(|rel| !valid_rel(rel)) {
            report.log.push(format!("save copy: {dir} names {rel}, which is no save file; skipped"));
            report.unreadable += 1;
            continue;
        }
        // An older version copied the private files too. They were only true beside the files of that time.
        manifest.files.retain(|rel, _| !crate::moments::outside::is_private(Path::new(rel)));
        // What the folder names, all of it: the next copy goes by whether that is still so.
        let listed: BTreeMap<String, FileInfo> = manifest.files.clone().into_iter().chain(fonts).collect();
        let Some(target) = target_key(&manifest, known, &claimed) else {
            report.unmatched += 1;
            continue;
        };
        claimed.insert(target.clone());
        let entry = known.iter().find(|k| k.key == target);
        let name = name_of(entry, &target);
        if is_ready(data, &target).unwrap_or(true) {
            report.log.push(format!("save copy: {name} doesn't have all of its saves back yet"));
            report.busy += 1;
            continue;
        }
        let local = local_infos(data, &target, index.games.get(&target).map(|s| &s.files));
        let local_sha: BTreeMap<String, FileInfo> = local.iter().map(|(rel, (info, _))| (rel.clone(), info.clone())).collect();
        if local.is_empty() {
            // Not while the game plays: its core started with no save and would write over what comes back.
            let _lock = match try_lock_game(data, &target) {
                Ok(Some(lock)) => lock,
                Ok(None) => {
                    report.log.push(format!("save copy: {name} is playing; its copy in {dir} is brought back later"));
                    report.busy += 1;
                    continue;
                }
                Err(e) => {
                    report.log.push(format!("save copy: {name} not restored from {dir}: no lock: {e}"));
                    report.failed += 1;
                    continue;
                }
            };
            match bring_back(data, store, dir, &target, &manifest) {
                Ok(()) => {
                    index.games.insert(target.clone(), Synced { dir: dir.clone(), files: listed.clone(), unfinished: false });
                    index.conflicts.remove(&target);
                    report.restored_games += 1;
                    report.log.push(format!("save copy: {name} has its saves back from {dir}"));
                }
                Err(Trouble::Failed(why)) => {
                    report.log.push(format!("save copy: {name} not restored from {dir}: {why}"));
                    report.failed += 1;
                }
                Err(trouble) => {
                    report.trouble = Some(trouble);
                    break;
                }
            }
        } else if same_sha(&local_sha, &manifest.files) {
            index.games.insert(target.clone(), Synced { dir: dir.clone(), files: listed.clone(), unfinished: false });
            index.conflicts.remove(&target);
        } else {
            let base = index.games.get(&target).map(|s| &s.files);
            let phone_unchanged = base.is_some_and(|b| local_sha.iter().all(|(rel, f)| b.get(rel).is_some_and(|x| x.sha == f.sha)));
            if phone_unchanged && !base.is_some_and(|b| same_sha(b, &listed)) {
                report.log.push(format!("save copy: the copy of {name} ({dir}) is newer than this phone's files; nothing overwritten"));
                report.copy_newer.push(name);
            } else {
                report.log.push(format!("save copy: conflict for {name} ({dir}): the phone has saves that differ from the copy; nothing overwritten"));
                index.conflicts.insert(target.clone(), name.clone());
                report.conflicts.push(name);
            }
        }
    }
    if report.trouble.is_none() {
        index.last = now.max(index.last);
    }
    if let Err(e) = index.save(data) {
        report.log.push(format!("save copy: the state could not be kept: {e}"));
    }
    report
}

/// For the Settings page: what the copies' state is in words (the page translates them).
pub fn state_words(data: &Path) -> Option<String> {
    let index = Index::load(data);
    match index.conflicts.len() {
        0 => None,
        1 => Some("1 game's saves differ from the copy in your folder. Nothing was overwritten.".to_string()),
        n => Some(format!("{n} games' saves differ from the copies in your folder. Nothing was overwritten.")),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::{Cell, RefCell};

    const ZELDA: &str = "00000000000000aa";
    const MARIO: &str = "00000000000000bb";

    /// A game that ended is not "still playing" for the next start or restore because a program starting meanwhile holds
    /// its lock file.
    #[test]
    fn a_games_lock_ends_with_it() {
        let d = tempfile::tempdir().unwrap();
        let playing = try_lock_game(d.path(), ZELDA).unwrap().expect("nobody plays");
        assert!(try_lock_game(d.path(), ZELDA).unwrap().is_none(), "it plays");
        assert!(try_lock_game(d.path(), MARIO).unwrap().is_some(), "another game is free");
        let inherited = playing._file.try_clone().unwrap();
        drop(playing);
        assert!(try_lock_game(d.path(), ZELDA).unwrap().is_some(), "it ended");
        drop(inherited);
    }

    /// A folder as Android shows it: plain directories under a root, one folder per game.
    struct Dir {
        root: PathBuf,
        /// Reads that fail, to see what is said.
        trouble: RefCell<Option<Trouble>>,
        puts: Cell<usize>,
        /// Stop (as a killed app would) after this many files.
        die_after: Cell<Option<usize>>,
        /// Every write (file, list, removal) counted; at `cut_at` half of it lands and that write and all after fail,
        /// as when the card is pulled or the app killed there.
        writes: Cell<usize>,
        cut_at: Cell<Option<usize>>,
        /// After the cut every write fails too (the card is out, the app is gone); else only that one failed.
        cut_dead: Cell<bool>,
        /// copy.json can't be read just now (the provider lists it but won't open it).
        main_unreadable: Cell<bool>,
        /// The next copy.json write fails (after copy.next.json went through).
        main_write_fails: Cell<bool>,
        /// Another phone's copy.json, published in the folder read when this phone reads copy.next.json next.
        published_on_next_read: RefCell<Option<String>>,
    }
    impl Dir {
        fn new(root: &Path) -> Dir {
            Dir { root: root.join(FOLDER), trouble: RefCell::new(None), puts: Cell::new(0), die_after: Cell::new(None), writes: Cell::new(0), cut_at: Cell::new(None), cut_dead: Cell::new(true), main_unreadable: Cell::new(false), main_write_fails: Cell::new(false), published_on_next_read: RefCell::new(None) }
        }
        fn check(&self) -> Result<(), Trouble> {
            self.trouble.borrow().clone().map_or(Ok(()), Err)
        }
        /// Ok(true): this write is cut (half of it lands, then Err).
        fn write_step(&self) -> Result<bool, Trouble> {
            let n = self.writes.get();
            self.writes.set(n + 1);
            match self.cut_at.get() {
                Some(cut) if n > cut && self.cut_dead.get() => Err(Trouble::Gone),
                Some(cut) if n > cut => Ok(false),
                Some(cut) => Ok(n == cut),
                None => Ok(false),
            }
        }
        fn write_file(&self, to: &Path, bytes: &[u8]) -> Result<(), Trouble> {
            std::fs::create_dir_all(to.parent().unwrap()).map_err(|e| Trouble::Failed(e.to_string()))?;
            if self.write_step()? {
                // Opened for truncation, half of it written.
                std::fs::write(to, &bytes[..bytes.len() / 2]).unwrap();
                return Err(Trouble::Gone);
            }
            std::fs::write(to, bytes).map_err(|e| Trouble::Failed(e.to_string()))
        }
    }
    impl Store for Dir {
        fn games(&self) -> Result<Vec<String>, Trouble> {
            self.check()?;
            let Ok(read) = std::fs::read_dir(&self.root) else { return Ok(Vec::new()) };
            Ok(read.flatten().filter(|e| e.path().is_dir()).filter_map(|e| e.file_name().to_str().map(str::to_string)).collect())
        }
        fn manifest(&self, dir: &str, name: &str) -> Result<Option<String>, Trouble> {
            self.check()?;
            if name == MANIFEST && self.main_unreadable.get() && self.root.join(dir).join(name).exists() {
                return Err(Trouble::Failed("can't be opened".into()));
            }
            if name == MANIFEST_NEXT {
                if let Some(text) = self.published_on_next_read.borrow_mut().take() {
                    std::fs::write(self.root.join(dir).join(MANIFEST), text).unwrap();
                }
            }
            Ok(std::fs::read_to_string(self.root.join(dir).join(name)).ok())
        }
        fn put(&self, dir: &str, rel: &str, from: &Path) -> Result<(), Trouble> {
            self.check()?;
            if self.die_after.get() == Some(self.puts.get()) {
                // Half a file, then nothing more.
                let to = self.root.join(dir).join(rel);
                std::fs::create_dir_all(to.parent().unwrap()).unwrap();
                let bytes = std::fs::read(from).unwrap();
                std::fs::write(to, &bytes[..bytes.len() / 2]).unwrap();
                return Err(Trouble::Failed("killed".into()));
            }
            self.puts.set(self.puts.get() + 1);
            self.write_file(&self.root.join(dir).join(rel), &std::fs::read(from).map_err(|e| Trouble::Failed(e.to_string()))?)
        }
        fn put_manifest(&self, dir: &str, name: &str, text: &str) -> Result<(), Trouble> {
            self.check()?;
            if name == MANIFEST && self.main_write_fails.replace(false) {
                return Err(Trouble::Failed("copy.json not written".into()));
            }
            self.write_file(&self.root.join(dir).join(name), text.as_bytes())
        }
        fn remove(&self, dir: &str, rel: &str) -> Result<(), Trouble> {
            self.check()?;
            self.write_step()?;
            let path = self.root.join(dir).join(rel);
            let _ = if path.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
            Ok(())
        }
        fn get(&self, dir: &str, rel: &str, to: &Path) -> Result<(), Trouble> {
            self.check()?;
            std::fs::copy(self.root.join(dir).join(rel), to).map(|_| ()).map_err(|e| Trouble::Failed(e.to_string()))
        }
    }

    fn write(data: &Path, name: &str, bytes: &[u8], written_s: u64) {
        let path = data.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        std::fs::File::options().write(true).open(&path).unwrap().set_modified(UNIX_EPOCH + std::time::Duration::from_secs(written_s)).unwrap();
    }
    fn read(data: &Path, name: &str) -> Option<Vec<u8>> {
        std::fs::read(data.join(name)).ok()
    }
    fn known() -> Vec<Known> {
        vec![
            Known { key: ZELDA.into(), system: "gba".into(), file: "Zelda.gba".into(), title: "Zelda: Minish Cap".into(), core: String::new() },
            Known { key: MARIO.into(), system: "snes".into(), file: "Mario.sfc".into(), title: "Mario".into(), core: String::new() },
        ]
    }
    /// A phone that played Zelda (battery save, a moment, a slot with its picture) and Mario (a moment).
    fn played() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), &format!("saves/{ZELDA}/Zelda.srm"), b"hearts", 1_000);
        write(d.path(), &format!("states/{ZELDA}/Zelda.pstate.auto.z"), b"moment", 2_000);
        write(d.path(), &format!("states/{ZELDA}/Zelda.pstate1"), b"slot one", 1_500);
        write(d.path(), &format!("states/{ZELDA}/Zelda.pstate1.png"), b"picture", 1_500);
        write(d.path(), &format!("states/{MARIO}/Mario.pstate.auto.z"), b"world 4", 3_000);
        // What a half-written file and a game that was only started leave.
        write(d.path(), &format!("states/{MARIO}/Mario.pstate2.tmp"), b"half", 3_000);
        std::fs::create_dir_all(d.path().join("saves/00000000000000cc")).unwrap();
        d
    }
    fn folder() -> tempfile::TempDir {
        tempfile::tempdir().unwrap()
    }
    fn dir_of(store: &Dir, key: &str) -> String {
        store.games().unwrap().into_iter().find(|d| key_of_dir(d) == Some(key)).unwrap()
    }

    #[test]
    fn a_game_that_ended_is_copied_into_a_folder_of_its_own() {
        let (phone, shared) = (played(), folder());
        let store = Dir::new(shared.path());
        let report = copy_games(phone.path(), &known(), None, &store, 5_000);
        assert_eq!((report.copied_games, report.copied_files, report.failed), (2, 5, 0), "{report:?}");
        assert!(report.sentence().unwrap().contains("Copied the saves of 2 games"));
        let zelda = dir_of(&store, ZELDA);
        assert_eq!(zelda, format!("Zelda_ Minish Cap [{ZELDA}]"), "a name for people; the key finds it again");
        assert_eq!(read(&store.root, &format!("{zelda}/saves/Zelda.srm")).as_deref(), Some(&b"hearts"[..]));
        assert_eq!(read(&store.root, &format!("{zelda}/states/Zelda.pstate1.png")).as_deref(), Some(&b"picture"[..]));
        assert!(!store.root.join(dir_of(&store, MARIO)).join("states/Mario.pstate2.tmp").exists(), "a half-written file is not a save");
        let manifest = parse_manifest(&std::fs::read_to_string(store.root.join(&zelda).join(MANIFEST)).unwrap()).unwrap();
        assert_eq!((manifest.key.as_str(), manifest.system.as_str(), manifest.files.len()), (ZELDA, "gba", 4));
        assert_eq!(manifest.files["saves/Zelda.srm"].ms, 1_000_000);
    }

    #[test]
    fn nothing_is_written_when_nothing_changed_and_a_new_save_goes_over_the_old_copy() {
        let (phone, shared) = (played(), folder());
        let store = Dir::new(shared.path());
        copy_games(phone.path(), &known(), None, &store, 5_000);
        let puts = store.puts.get();
        let again = copy_games(phone.path(), &known(), None, &store, 6_000);
        assert_eq!((again.copied_games, store.puts.get()), (0, puts), "no file is written again");
        assert!(again.sentence().is_none(), "nothing to say");
        // Zelda is played on: a newer battery save.
        write(phone.path(), &format!("saves/{ZELDA}/Zelda.srm"), b"more hearts", 7_000);
        let report = copy_games(phone.path(), &known(), Some(&[ZELDA.to_string()]), &store, 8_000);
        assert_eq!((report.copied_games, report.copied_files, report.conflicts.len()), (1, 1, 0), "{report:?}");
        // The new save went to its other place; the old one went once the list named the new one.
        let zelda = dir_of(&store, ZELDA);
        assert_eq!(read(&store.root, &format!("{zelda}/{ALT}/saves/Zelda.srm")).as_deref(), Some(&b"more hearts"[..]));
        assert_eq!(read(&store.root, &format!("{zelda}/saves/Zelda.srm")), None);
        // Played on once more: back to the first place, and the other one is gone with its folder.
        write(phone.path(), &format!("saves/{ZELDA}/Zelda.srm"), b"all hearts", 9_000);
        copy_games(phone.path(), &known(), Some(&[ZELDA.to_string()]), &store, 10_000);
        assert_eq!(read(&store.root, &format!("{zelda}/saves/Zelda.srm")).as_deref(), Some(&b"all hearts"[..]));
        assert!(!store.root.join(&zelda).join(ALT).exists());
        let fresh = tempfile::tempdir().unwrap();
        assert_eq!(restore(fresh.path(), &known(), &store, 11_000).restored_games, 2);
        assert_eq!(read(fresh.path(), &format!("saves/{ZELDA}/Zelda.srm")).as_deref(), Some(&b"all hearts"[..]));
    }

    /// A restore ran in the launcher while the player started the same game. The core loaded
    /// an empty save folder, the restore then put the old save in, and the game's next save replaced it. A playing game
    /// holds its lock: the restore leaves it alone (its copy stays in the folder) and brings it back after the game.
    #[test]
    fn a_restore_leaves_a_game_that_plays_alone_and_brings_it_back_after() {
        let (phone, shared) = (played(), folder());
        let store = Dir::new(shared.path());
        copy_games(phone.path(), &known(), None, &store, 5_000);
        let fresh = tempfile::tempdir().unwrap();
        // The player started Zelda on the new install: its folders are there, empty, and it holds the game's lock.
        std::fs::create_dir_all(fresh.path().join(format!("saves/{ZELDA}"))).unwrap();
        let playing = lock_game(fresh.path(), ZELDA, std::time::Duration::ZERO).unwrap().expect("nobody else has it");
        let report = restore(fresh.path(), &known(), &store, 9_000);
        assert_eq!((report.restored_games, report.busy, report.failed), (1, 1, 0), "{report:?}");
        assert_eq!(read(fresh.path(), &format!("saves/{ZELDA}/Zelda.srm")), None, "nothing moves under the running game");
        assert_eq!(read(fresh.path(), &format!("states/{MARIO}/Mario.pstate.auto.z")).as_deref(), Some(&b"world 4"[..]), "other games come back");
        assert!(read(&store.root, &format!("{}/saves/Zelda.srm", dir_of(&store, ZELDA))).is_some(), "the copy stays in the folder");
        // The game ends without a save of its own: the next look brings Zelda back.
        drop(playing);
        let after = restore(fresh.path(), &known(), &store, 10_000);
        assert_eq!((after.restored_games, after.busy), (1, 0), "{after:?}");
        assert_eq!(read(fresh.path(), &format!("saves/{ZELDA}/Zelda.srm")).as_deref(), Some(&b"hearts"[..]));
    }

    /// The other order of #3: the restore has the game's lock while its files come in, so a start in that moment waits
    /// (`lock_game`) and its core sees the save that came back; a start whose wait runs out is refused with our sentence.
    #[test]
    fn a_start_waits_while_the_restore_of_its_game_moves_files() {
        struct Watched<'a> {
            dir: &'a Dir,
            data: &'a Path,
            seen: Cell<Option<bool>>,
        }
        impl Store for Watched<'_> {
            fn games(&self) -> Result<Vec<String>, Trouble> { self.dir.games() }
            fn manifest(&self, dir: &str, name: &str) -> Result<Option<String>, Trouble> { self.dir.manifest(dir, name) }
            fn put(&self, dir: &str, rel: &str, from: &Path) -> Result<(), Trouble> { self.dir.put(dir, rel, from) }
            fn put_manifest(&self, dir: &str, name: &str, text: &str) -> Result<(), Trouble> { self.dir.put_manifest(dir, name, text) }
            fn remove(&self, dir: &str, rel: &str) -> Result<(), Trouble> { self.dir.remove(dir, rel) }
            fn get(&self, dir: &str, rel: &str, to: &Path) -> Result<(), Trouble> {
                // A player starting Zelda now (another process: another open file) can't have the lock.
                if key_of_dir(dir) == Some(ZELDA) && self.seen.get().is_none() {
                    self.seen.set(Some(lock_game(self.data, ZELDA, std::time::Duration::from_millis(120)).unwrap().is_some()));
                }
                self.dir.get(dir, rel, to)
            }
        }
        let (phone, shared) = (played(), folder());
        let dir = Dir::new(shared.path());
        copy_games(phone.path(), &known(), None, &dir, 5_000);
        let fresh = tempfile::tempdir().unwrap();
        let store = Watched { dir: &dir, data: fresh.path(), seen: Cell::new(None) };
        let report = restore(fresh.path(), &known(), &store, 9_000);
        assert_eq!(report.restored_games, 2, "{report:?}");
        assert_eq!(store.seen.get(), Some(false), "a start during the restore of its game doesn't get the lock");
        // Once the restore is done, the start goes on, and the save is there for its core.
        assert!(lock_game(fresh.path(), ZELDA, std::time::Duration::from_secs(1)).unwrap().is_some());
        assert_eq!(read(fresh.path(), &format!("saves/{ZELDA}/Zelda.srm")).as_deref(), Some(&b"hearts"[..]));
        // A restore that takes a while: the start waits for it and then has the lock.
        let held = try_lock_game(fresh.path(), MARIO).unwrap().unwrap();
        let release = std::thread::spawn(move || { std::thread::sleep(std::time::Duration::from_millis(200)); drop(held); });
        let at = std::time::Instant::now();
        assert!(lock_game(fresh.path(), MARIO, std::time::Duration::from_secs(5)).unwrap().is_some());
        assert!(at.elapsed() >= std::time::Duration::from_millis(150), "it waited for the restore");
        release.join().unwrap();
        // The player's sentence for a wait that runs out is ours (translated, `save_trouble::shown`).
        assert_eq!(crate::save_trouble::shown(RESTORE_RUNNING, crate::save_trouble::START_FAILED), RESTORE_RUNNING);
        assert!(try_lock_game(fresh.path(), "../../etc").is_err(), "only a game key names a lock");
    }

    #[test]
    fn saves_come_back_after_uninstalling_the_app_and_a_moment_stays_newer_than_the_battery_save() {
        let (phone, shared) = (played(), folder());
        let store = Dir::new(shared.path());
        copy_games(phone.path(), &known(), None, &store, 5_000);
        // The app is removed and installed again: no saves, no state, the same folder chosen again.
        let fresh = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(fresh.path().join(format!("saves/{ZELDA}"))).unwrap(); // a start made the folders
        let report = restore(fresh.path(), &known(), &store, 9_000);
        assert_eq!((report.restored_games, report.conflicts.len(), report.failed), (2, 0, 0), "{report:?}");
        assert_eq!(report.sentence().unwrap(), "2 games have their saves back from your folder.");
        for (name, bytes) in [
            (format!("saves/{ZELDA}/Zelda.srm"), &b"hearts"[..]),
            (format!("states/{ZELDA}/Zelda.pstate.auto.z"), b"moment"),
            (format!("states/{ZELDA}/Zelda.pstate1"), b"slot one"),
            (format!("states/{MARIO}/Mario.pstate.auto.z"), b"world 4"),
        ] {
            assert_eq!(read(fresh.path(), &name).as_deref(), Some(bytes), "{name}");
        }
        let at = |name: String| std::fs::metadata(fresh.path().join(name)).unwrap().modified().unwrap().duration_since(UNIX_EPOCH).unwrap().as_secs();
        assert_eq!((at(format!("saves/{ZELDA}/Zelda.srm")), at(format!("states/{ZELDA}/Zelda.pstate.auto.z"))), (1_000, 2_000), "their order in time comes back");
        assert!(!fresh.path().join("copy-restore.part").exists());
        // Playing on copies again without a conflict: the restore is the base.
        write(fresh.path(), &format!("saves/{ZELDA}/Zelda.srm"), b"later hearts", 12_000);
        let next = copy_games(fresh.path(), &known(), Some(&[ZELDA.to_string()]), &store, 13_000);
        assert_eq!((next.copied_files, next.conflicts.len()), (1, 0), "{next:?}");
        // And a restore that finds everything in place does nothing and says nothing.
        assert!(restore(fresh.path(), &known(), &store, 14_000).sentence().is_none());
    }

    #[test]
    fn a_game_with_the_same_file_name_gets_its_saves_under_its_new_key() {
        // The folder's identity differs on the new phone: the game is found by console and file.
        let (phone, shared) = (played(), folder());
        let store = Dir::new(shared.path());
        copy_games(phone.path(), &known(), None, &store, 5_000);
        let moved: Vec<Known> = known().into_iter().map(|mut k| { k.key = k.key.replace("00000000000000", "11111111111111"); k }).collect();
        let fresh = tempfile::tempdir().unwrap();
        let report = restore(fresh.path(), &moved, &store, 9_000);
        assert_eq!(report.restored_games, 2, "{report:?}");
        assert_eq!(read(fresh.path(), "saves/11111111111111aa/Zelda.srm").as_deref(), Some(&b"hearts"[..]));
    }

    #[test]
    fn a_copy_is_never_overwritten_by_older_saves_and_the_conflict_is_logged() {
        let (phone, shared) = (played(), folder());
        let store = Dir::new(shared.path());
        copy_games(phone.path(), &known(), None, &store, 5_000);
        let copy_before = read(&store.root, &format!("{}/saves/Zelda.srm", dir_of(&store, ZELDA))).unwrap();
        // The app was installed again and Zelda played a while before the folder was chosen: a fresh, shorter save.
        let fresh = tempfile::tempdir().unwrap();
        write(fresh.path(), &format!("saves/{ZELDA}/Zelda.srm"), b"new game", 4_000);
        let report = restore(fresh.path(), &known(), &store, 9_000);
        assert_eq!(report.conflicts, vec!["Zelda: Minish Cap".to_string()], "{report:?}");
        assert!(report.log.iter().any(|l| l.contains("conflict") && l.contains("nothing overwritten")), "{:?}", report.log);
        assert_eq!(read(fresh.path(), &format!("saves/{ZELDA}/Zelda.srm")).as_deref(), Some(&b"new game"[..]), "the phone's file stays");
        assert!(read(fresh.path(), &format!("states/{ZELDA}/Zelda.pstate1")).is_none(), "no file of the copy is mixed into a game that has its own");
        // Copying must not push the new save over the copy either, even though it is the newer one by time.
        write(fresh.path(), &format!("saves/{ZELDA}/Zelda.srm"), b"new game", 99_000);
        let report = copy_games(fresh.path(), &known(), Some(&[ZELDA.to_string()]), &store, 100_000);
        assert_eq!((report.conflicts.len(), report.copied_files), (1, 0), "{report:?}");
        assert_eq!(read(&store.root, &format!("{}/saves/Zelda.srm", dir_of(&store, ZELDA))).unwrap(), copy_before, "the copy is as it was");
        assert!(report.sentence().unwrap().contains("Nothing was overwritten"));
        assert_eq!(state_words(fresh.path()).as_deref(), Some("1 game's saves differ from the copy in your folder. Nothing was overwritten."));
    }

    #[test]
    fn an_older_save_on_the_phone_never_replaces_a_newer_copy() {
        // This phone copied, the copy is as it left it, but a file here is older than the copy's (a restored card's clock).
        let (phone, shared) = (played(), folder());
        let store = Dir::new(shared.path());
        copy_games(phone.path(), &known(), None, &store, 5_000);
        write(phone.path(), &format!("saves/{ZELDA}/Zelda.srm"), b"other", 500);
        let report = copy_games(phone.path(), &known(), Some(&[ZELDA.to_string()]), &store, 6_000);
        assert_eq!((report.conflicts.len(), report.copied_files), (1, 0), "{report:?}");
        assert_eq!(read(&store.root, &format!("{}/saves/Zelda.srm", dir_of(&store, ZELDA))).as_deref(), Some(&b"hearts"[..]));
    }

    #[test]
    fn a_copy_that_another_phone_wrote_is_left_alone() {
        let (phone, shared) = (played(), folder());
        let store = Dir::new(shared.path());
        copy_games(phone.path(), &known(), None, &store, 5_000);
        // Another phone put a newer save into the shared folder (its list says so).
        let zelda = dir_of(&store, ZELDA);
        let mut manifest = parse_manifest(&std::fs::read_to_string(store.root.join(&zelda).join(MANIFEST)).unwrap()).unwrap();
        std::fs::write(store.root.join(&zelda).join("saves/Zelda.srm"), b"elsewhere").unwrap();
        manifest.files.get_mut("saves/Zelda.srm").unwrap().sha = sha256(&store.root.join(&zelda).join("saves/Zelda.srm")).unwrap();
        manifest.files.get_mut("saves/Zelda.srm").unwrap().ms = 50_000_000;
        std::fs::write(store.root.join(&zelda).join(MANIFEST), serde_json::to_string(&manifest).unwrap()).unwrap();
        let report = copy_games(phone.path(), &known(), Some(&[ZELDA.to_string()]), &store, 60_000);
        assert_eq!((report.copy_newer.len(), report.conflicts.len(), report.copied_files), (1, 0, 0), "{report:?}");
        assert_eq!(read(&store.root, &format!("{zelda}/saves/Zelda.srm")).as_deref(), Some(&b"elsewhere"[..]));
    }

    /// Two phones with the same agreed copy both played Zelda. Phone B's write lands in the
    /// same place right after phone A's (the places are not per phone), before A publishes. A must not publish a list
    /// for bytes that are no longer its own: the folder's list always matches its bytes, so a fresh install restores.
    #[test]
    fn two_phones_copying_the_same_game_at_once_never_publish_a_list_for_the_others_bytes() {
        struct Between<'a> {
            dir: &'a Dir,
            /// Runs once, right after this phone's last file is written.
            meanwhile: RefCell<Option<Box<dyn FnOnce(&str, &str) + 'a>>>,
        }
        impl Store for Between<'_> {
            fn games(&self) -> Result<Vec<String>, Trouble> { self.dir.games() }
            fn manifest(&self, dir: &str, name: &str) -> Result<Option<String>, Trouble> { self.dir.manifest(dir, name) }
            fn put(&self, dir: &str, rel: &str, from: &Path) -> Result<(), Trouble> {
                self.dir.put(dir, rel, from)?;
                if let Some(other) = self.meanwhile.borrow_mut().take() {
                    other(dir, rel);
                }
                Ok(())
            }
            fn put_manifest(&self, dir: &str, name: &str, text: &str) -> Result<(), Trouble> { self.dir.put_manifest(dir, name, text) }
            fn remove(&self, dir: &str, rel: &str) -> Result<(), Trouble> { self.dir.remove(dir, rel) }
            fn get(&self, dir: &str, rel: &str, to: &Path) -> Result<(), Trouble> { self.dir.get(dir, rel, to) }
        }
        // The other phone only wrote its file so far, or it wrote it and published its list.
        for publishes in [false, true] {
            let (a, shared) = (played(), folder());
            let dir = Dir::new(shared.path());
            copy_games(a.path(), &known(), None, &dir, 5_000);
            let b = tempfile::tempdir().unwrap();
            assert_eq!(restore(b.path(), &known(), &dir, 6_000).restored_games, 2);
            write(a.path(), &format!("saves/{ZELDA}/Zelda.srm"), b"phone a", 20_000);
            write(b.path(), &format!("saves/{ZELDA}/Zelda.srm"), b"phone b", 21_000);
            let zelda = dir_of(&dir, ZELDA);
            let between = Between {
                dir: &dir,
                meanwhile: RefCell::new(Some(Box::new(|folder: &str, place: &str| {
                    if publishes {
                        let report = copy_games(b.path(), &known(), Some(&[ZELDA.to_string()]), &dir, 22_000);
                        assert_eq!(report.copied_files, 1, "{report:?}");
                    } else {
                        assert_eq!(folder, zelda);
                        std::fs::write(dir.root.join(folder).join(place), b"phone b").unwrap();
                    }
                }))),
            };
            let report = copy_games(a.path(), &known(), Some(&[ZELDA.to_string()]), &between, 23_000);
            assert_eq!((report.conflicts.len(), report.copied_games), (1, 0), "publishes {publishes}: {report:?}");
            if !publishes {
                // B goes on and publishes its own copy.
                assert_eq!(copy_games(b.path(), &known(), Some(&[ZELDA.to_string()]), &dir, 24_000).copied_files, 1);
            }
            // Whatever the folder's list names, its bytes are there: a fresh install gets phone B's save back.
            let fresh = tempfile::tempdir().unwrap();
            let back = restore(fresh.path(), &known(), &dir, 30_000);
            assert_eq!((back.restored_games, back.failed), (2, 0), "publishes {publishes}: {back:?}");
            assert_eq!(read(fresh.path(), &format!("saves/{ZELDA}/Zelda.srm")).as_deref(), Some(&b"phone b"[..]), "publishes {publishes}");
            assert_eq!(read(a.path(), &format!("saves/{ZELDA}/Zelda.srm")).as_deref(), Some(&b"phone a"[..]), "A's own save stays");
            assert!(!a.path().join("copy-check.part").exists());
        }
    }

    /// The check before publishing can't read back what it wrote (a full disk here, a provider that doesn't answer):
    /// that is a trouble tried again next time, not a conflict, and nothing is published (review of the fix).
    #[test]
    fn a_read_back_that_fails_is_tried_again_and_never_taken_for_a_conflict() {
        struct NoReading<'a>(&'a Dir);
        impl Store for NoReading<'_> {
            fn games(&self) -> Result<Vec<String>, Trouble> { self.0.games() }
            fn manifest(&self, dir: &str, name: &str) -> Result<Option<String>, Trouble> { self.0.manifest(dir, name) }
            fn put(&self, dir: &str, rel: &str, from: &Path) -> Result<(), Trouble> { self.0.put(dir, rel, from) }
            fn put_manifest(&self, dir: &str, name: &str, text: &str) -> Result<(), Trouble> { self.0.put_manifest(dir, name, text) }
            fn remove(&self, dir: &str, rel: &str) -> Result<(), Trouble> { self.0.remove(dir, rel) }
            fn get(&self, _: &str, _: &str, _: &Path) -> Result<(), Trouble> { Err(Trouble::Failed("no room to read it back".into())) }
        }
        let (phone, shared) = (played(), folder());
        let dir = Dir::new(shared.path());
        copy_games(phone.path(), &known(), None, &dir, 5_000);
        let zelda = dir_of(&dir, ZELDA);
        let list_before = std::fs::read_to_string(dir.root.join(&zelda).join(MANIFEST)).unwrap();
        write(phone.path(), &format!("saves/{ZELDA}/Zelda.srm"), b"later hearts", 20_000);
        let report = copy_games(phone.path(), &known(), Some(&[ZELDA.to_string()]), &NoReading(&dir), 21_000);
        assert!(report.conflicts.is_empty(), "{report:?}");
        assert_eq!(report.copied_games, 0, "{report:?}");
        assert_eq!(std::fs::read_to_string(dir.root.join(&zelda).join(MANIFEST)).unwrap(), list_before, "nothing published");
        // Next time, with the folder answering again, the copy goes through.
        let again = copy_games(phone.path(), &known(), Some(&[ZELDA.to_string()]), &dir, 22_000);
        assert_eq!((again.copied_games, again.conflicts.len()), (1, 0), "{again:?}");
    }

    #[test]
    fn without_access_nothing_is_copied_and_the_player_is_told() {
        let (phone, shared) = (played(), folder());
        let store = Dir::new(shared.path());
        *store.trouble.borrow_mut() = Some(Trouble::NoAccess);
        let report = copy_games(phone.path(), &known(), None, &store, 5_000);
        assert_eq!(report.trouble, Some(Trouble::NoAccess));
        assert_eq!(report.sentence().unwrap(), NO_ACCESS, "a sentence, not silence");
        assert!(!store.root.exists());
        assert!(Index::load(phone.path()).games.is_empty(), "a failed copy is not remembered as done");
        assert_eq!(stale(phone.path()).len(), 2, "so it is tried again");
        // The folder is gone (the card was pulled).
        *store.trouble.borrow_mut() = Some(Trouble::Gone);
        let report = restore(tempfile::tempdir().unwrap().path(), &known(), &store, 5_000);
        assert_eq!(report.sentence().unwrap(), GONE);
    }

    /// What a new install gets back from the folder, by file, and what the restore said.
    fn restored(store: &Dir) -> (Report, BTreeMap<String, Vec<u8>>) {
        let fresh = tempfile::tempdir().unwrap();
        let report = restore(fresh.path(), &known(), store, 90_000);
        let mut all = BTreeMap::new();
        for folder in FOLDERS {
            let mut found = Vec::new();
            files_under(&fresh.path().join(folder), &mut Vec::new(), &mut found);
            for (parts, path) in found {
                all.insert(format!("{folder}/{}", parts.join("/")), std::fs::read(path).unwrap());
            }
        }
        (report, all)
    }
    fn of_game(files: &BTreeMap<String, Vec<u8>>, key: &str) -> BTreeMap<String, Vec<u8>> {
        files.iter().filter(|(rel, _)| rel.split('/').nth(1) == Some(key)).map(|(r, b)| (r.clone(), b.clone())).collect()
    }
    /// Zelda's battery save and moment and Mario's moment, played on in session `n`.
    fn play_on(phone: &Path, n: u64) {
        let at = 10_000 + n * 1_000;
        write(phone, &format!("saves/{ZELDA}/Zelda.srm"), format!("hearts {n}").as_bytes(), at);
        write(phone, &format!("states/{ZELDA}/Zelda.pstate.auto.z"), format!("moment {n}").as_bytes(), at);
        write(phone, &format!("states/{MARIO}/Mario.pstate.auto.z"), format!("world {n}").as_bytes(), at);
    }
    /// A phone and its folder after the first copy and `sessions` more, each copied.
    fn copied(sessions: u64) -> (tempfile::TempDir, tempfile::TempDir, Dir) {
        let (phone, shared) = (played(), folder());
        let store = Dir::new(shared.path());
        assert_eq!(copy_games(phone.path(), &known(), None, &store, 5_000).copied_games, 2);
        for n in 0..sessions {
            play_on(phone.path(), n);
            let report = copy_games(phone.path(), &known(), None, &store, 6_000 + n);
            assert_eq!((report.copied_games, report.failed, report.conflicts.len()), (2, 0, 0), "{report:?}");
        }
        (phone, shared, store)
    }

    #[test]
    fn a_refresh_of_the_copy_cut_at_any_step_keeps_the_last_whole_copy_readable() {
        // 0: the first refresh writes the other places; 1: back into the first ones; 2: once more.
        for sessions in 0..3 {
            let (_phone, _folder, store) = copied(sessions);
            let (said, before) = restored(&store);
            assert_eq!(said.restored_games, 2, "{said:?}");
            // How many writes a whole refresh takes, and what it leaves.
            let (phone, _shared, store) = copied(sessions);
            play_on(phone.path(), sessions);
            let start = store.writes.get();
            copy_games(phone.path(), &known(), None, &store, 7_000);
            let steps = store.writes.get() - start;
            let (_, after) = restored(&store);
            assert_ne!(before, after);
            assert!(steps >= 5, "3 files and a list for each game: {steps}");
            for (cut_at, dead) in (0..steps).flat_map(|n| [(n, true), (n, false)]) {
                let (phone, _shared, store) = copied(sessions);
                play_on(phone.path(), sessions);
                store.cut_dead.set(dead);
                store.cut_at.set(Some(store.writes.get() + cut_at));
                copy_games(phone.path(), &known(), None, &store, 7_000);
                store.cut_at.set(None);
                // Reinstalled now: every game comes back, each as its last whole copy or as the new one.
                let (said, got) = restored(&store);
                assert_eq!((said.restored_games, said.failed, said.unreadable), (2, 0, 0), "{sessions}/{cut_at}/{dead}: {said:?}");
                for key in [ZELDA, MARIO] {
                    let game = of_game(&got, key);
                    assert!(game == of_game(&before, key) || game == of_game(&after, key), "{sessions}/{cut_at}/{dead} {key}: {game:?}");
                }
                // The next copy (the card is back) finishes it.
                let next = copy_games(phone.path(), &known(), None, &store, 8_000);
                assert_eq!((next.failed, next.conflicts.len(), next.trouble.clone()), (0, 0, None), "{sessions}/{cut_at}/{dead}: {next:?}");
                assert_eq!(restored(&store).1, after, "{sessions}/{cut_at}");
            }
            // A whole refresh leaves one place per file: the other one is gone.
            let game = store_files(&store, &dir_of(&store, ZELDA));
            assert_eq!(game.iter().filter(|f| f.ends_with("Zelda.srm")).count(), 1, "{game:?}");
        }
    }
    #[test]
    fn a_list_that_cant_be_read_just_now_is_read_from_its_twin_and_never_written_over() {
        let (phone, _folder, store) = copied(1);
        let zelda = dir_of(&store, ZELDA);
        let list = std::fs::read(store.root.join(&zelda).join(MANIFEST)).unwrap();
        store.main_unreadable.set(true);
        // A new install still gets every game back.
        let (said, _) = restored(&store);
        assert_eq!((said.restored_games, said.failed), (2, 0), "{said:?}");
        // A copy writes nothing for a game whose list it could not read, and says so.
        play_on(phone.path(), 5);
        let report = copy_games(phone.path(), &known(), None, &store, 9_000);
        assert_eq!((report.copied_games, report.failed), (0, 2), "{report:?}");
        assert_eq!(std::fs::read(store.root.join(&zelda).join(MANIFEST)).unwrap(), list, "copy.json untouched");
        store.main_unreadable.set(false);
        assert_eq!(copy_games(phone.path(), &known(), None, &store, 9_500).copied_games, 2);
    }
    #[test]
    fn a_copy_whose_second_list_was_not_written_is_finished_and_not_taken_for_another_phones() {
        let (phone, _folder, store) = copied(1);
        play_on(phone.path(), 2);
        store.main_write_fails.set(true);
        let cut = copy_games(phone.path(), &known(), Some(&[ZELDA.to_string()]), &store, 9_000);
        assert_eq!(cut.failed, 1, "{cut:?}");
        // Played on before the next copy: still this phone's own copy moving on, no conflict.
        play_on(phone.path(), 3);
        let next = copy_games(phone.path(), &known(), None, &store, 9_500);
        assert_eq!((next.copied_games, next.conflicts.len(), next.copy_newer.len(), next.failed), (2, 0, 0, 0), "{next:?}");
        let (said, got) = restored(&store);
        assert_eq!(said.restored_games, 2);
        assert_eq!(got[&format!("saves/{ZELDA}/Zelda.srm")], b"hearts 3");
    }

    /// A repair of copy.json (this phone's publish cut between its two lists, or copy.json cut or gone) never writes over a
    /// copy.json another phone published after this one read it: the repair looks again first and is tried next time.
    /// Before, both repairs wrote what they had decided on the first read (save safety 0.9, small items).
    #[test]
    fn a_repair_of_the_list_never_writes_over_another_phones_list_published_meanwhile() {
        let others = |store: &Dir, zelda: &str| {
            let mut list: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(store.root.join(zelda).join(MANIFEST)).unwrap()).unwrap();
            list["made"] = serde_json::json!(424_242);
            serde_json::to_string_pretty(&list).unwrap()
        };
        // 1. This phone's publish was cut after copy.next.json; the other phone's list lands while it reads that one.
        let (phone, _folder, store) = copied(1);
        play_on(phone.path(), 2);
        store.main_write_fails.set(true);
        assert_eq!(copy_games(phone.path(), &known(), Some(&[ZELDA.to_string()]), &store, 9_000).failed, 1);
        let zelda = dir_of(&store, ZELDA);
        let other = others(&store, &zelda);
        *store.published_on_next_read.borrow_mut() = Some(other.clone());
        let next = copy_games(phone.path(), &known(), Some(&[ZELDA.to_string()]), &store, 9_500);
        assert_eq!(std::fs::read_to_string(store.root.join(&zelda).join(MANIFEST)).unwrap(), other, "{next:?}");
        assert_eq!(next.failed, 1, "{next:?}");

        // 2. copy.json gone, copy.next.json whole; the other phone's list lands in between.
        let (phone, _folder, store) = copied(1);
        let zelda = dir_of(&store, ZELDA);
        let other = others(&store, &zelda);
        std::fs::remove_file(store.root.join(&zelda).join(MANIFEST)).unwrap();
        *store.published_on_next_read.borrow_mut() = Some(other.clone());
        play_on(phone.path(), 2);
        let next = copy_games(phone.path(), &known(), Some(&[ZELDA.to_string()]), &store, 9_500);
        assert_eq!(std::fs::read_to_string(store.root.join(&zelda).join(MANIFEST)).unwrap(), other, "{next:?}");
        assert_eq!(next.failed, 1, "{next:?}");
    }

    fn store_files(store: &Dir, dir: &str) -> Vec<String> {
        let mut found = Vec::new();
        files_under(&store.root.join(dir), &mut Vec::new(), &mut found);
        found.into_iter().map(|(parts, _)| parts.join("/")).collect()
    }

    #[test]
    fn a_copy_cut_short_is_not_taken_for_a_whole_one_and_is_finished_next_time() {
        let (phone, shared) = (played(), folder());
        let store = Dir::new(shared.path());
        store.die_after.set(Some(2));
        let report = copy_games(phone.path(), &known(), Some(&[ZELDA.to_string()]), &store, 5_000);
        assert_eq!(report.failed, 1, "{report:?}");
        // What a restore finds: the list holds the files that went through, and each is checked against it.
        store.die_after.set(None);
        let fresh = tempfile::tempdir().unwrap();
        let restored = restore(fresh.path(), &known(), &store, 6_000);
        assert!(restored.failed + restored.restored_games <= 1, "{restored:?}");
        let half = read(fresh.path(), &format!("saves/{ZELDA}/Zelda.srm"));
        assert!(half.is_none() || half.as_deref() == Some(&b"hearts"[..]), "never half a file: {half:?}");
        // The next copy writes everything again.
        let next = copy_games(phone.path(), &known(), Some(&[ZELDA.to_string()]), &store, 7_000);
        assert_eq!((next.failed, next.conflicts.len()), (0, 0), "{next:?}");
        let fresh = tempfile::tempdir().unwrap();
        assert_eq!(restore(fresh.path(), &known(), &store, 8_000).restored_games, 1);
        assert_eq!(read(fresh.path(), &format!("states/{ZELDA}/Zelda.pstate.auto.z")).as_deref(), Some(&b"moment"[..]));
    }

    /// A copy of an older version has the fonts of a PSP's NAND in it. The save comes back, the fonts stay in the copy, and the
    /// phone's own stay in the game. Playing on is copied then as ever, and is no conflict.
    #[test]
    fn a_psp_games_save_comes_back_beside_its_own_nand() {
        const PSP: &str = "00000000000000cc";
        let known = [Known { key: PSP.into(), system: "psp".into(), file: "Game.iso".into(), title: "Game".into(), core: String::new() }];
        let (save, font) = (format!("saves/{PSP}/PSP/SAVEDATA/ULUS10041/DATA.BIN"), format!("saves/{PSP}/PSP/NAND/data/ltn0.pgf"));
        let (old, shared) = (folder(), folder());
        write(old.path(), &save, b"chapter 3", 1_000);
        let store = Dir::new(shared.path());
        assert_eq!(copy_games(old.path(), &known, None, &store, 5_000).copied_games, 1);
        // The older version listed the fonts as well.
        let dir = dir_of(&store, PSP);
        write(&store.root.join(&dir), "saves/PSP/NAND/data/ltn0.pgf", b"their font", 1_000);
        for name in [MANIFEST, MANIFEST_NEXT] {
            let at = store.root.join(&dir).join(name);
            let mut list = parse_manifest(&std::fs::read_to_string(&at).unwrap()).unwrap();
            let sha = sha256(&store.root.join(&dir).join("saves/PSP/NAND/data/ltn0.pgf")).unwrap();
            list.files.insert("saves/PSP/NAND/data/ltn0.pgf".into(), FileInfo { ms: 1_000_000, size: 10, sha, alt: false });
            std::fs::write(at, serde_json::to_string(&list).unwrap()).unwrap();
        }
        for own in [false, true] {
            let phone = folder();
            if own {
                write(phone.path(), &font, b"my font", 900);
            }
            let report = restore(phone.path(), &known, &store, 6_000);
            assert_eq!((report.restored_games, report.failed, report.unreadable), (1, 0, 0), "{report:?}");
            assert_eq!(read(phone.path(), &save).as_deref(), Some(&b"chapter 3"[..]));
            assert_eq!(read(phone.path(), &font).as_deref(), own.then_some(&b"my font"[..]), "own {own}");
            let there = store.root.join(&dir).join("saves/PSP/NAND/data/ltn0.pgf");
            assert_eq!(std::fs::read(there).unwrap(), b"their font", "nothing goes from the copy");
            if own {
                write(phone.path(), &save, b"chapter 4", 7_000);
                let report = copy_games(phone.path(), &known, None, &store, 8_000);
                assert_eq!((report.copied_games, report.conflicts.len()), (1, 0), "{report:?}");
            }
        }
    }

    /// The process ends, or a move fails, at any step of a restore beside a PSP's own NAND. Whoever has the game's lock then finds
    /// all of its files or none, nothing half goes into the copy, and the next restore ends with all of them.
    #[test]
    fn a_restore_beside_a_nand_that_is_cut_never_leaves_half_of_the_files() {
        use crate::fsutil::owned::steps::record;
        const PSP: &str = "00000000000000cc";
        let known = [Known { key: PSP.into(), system: "psp".into(), file: "Game.iso".into(), title: "Game".into(), core: String::new() }];
        let font = format!("saves/{PSP}/PSP/NAND/data/ltn0.pgf");
        let all = ["saves/{}/PSP/SAVEDATA/A/DATA.BIN", "saves/{}/PSP/SAVEDATA/B/DATA.BIN", "saves/{}/PSP/SYSTEM/x.ini", "saves/{}/top.sav", "states/{}/Game.pstate.auto.z"].map(|n| n.replace("{}", PSP));
        let (old, shared) = (folder(), folder());
        for name in &all {
            write(old.path(), name, name.as_bytes(), 1_000);
        }
        let store = Dir::new(shared.path());
        assert_eq!(copy_games(old.path(), &known, None, &store, 5_000).copied_games, 1);
        let there = |d: &Path| all.iter().filter(|n| read(d, n).as_deref() == Some(n.as_bytes())).count();
        let make = || {
            let phone = folder();
            write(phone.path(), &font, b"my font", 900);
            phone
        };
        let phone = make();
        let steps = record(|_, _| None, || restore(phone.path(), &known, &store, 6_000)).1.len();
        assert_eq!(there(phone.path()), all.len());
        let mut halves = 0;
        for at in 0..steps {
            for ends in [true, false] {
                let (phone, what, mut n) = (make(), format!("step {at}, ends {ends}"), 0);
                let hook = move |_: &'static str, _: &Path| {
                    n += 1;
                    match n - 1 == at {
                        true if ends => std::panic::resume_unwind(Box::new("the process ends")),
                        true => Some(libc::EIO),
                        false => None,
                    }
                };
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| record(hook, || restore(phone.path(), &known, &store, 6_000))));
                let cut = there(phone.path());
                halves += usize::from(cut != 0 && cut != all.len());
                if at % 2 == 0 {
                    // The player, right after it.
                    assert!(try_lock_game(phone.path(), PSP).unwrap().is_some(), "{what}");
                    assert!([0, all.len()].contains(&there(phone.path())), "{what}: a game starts with {} files", there(phone.path()));
                } else {
                    copy_games(phone.path(), &known, None, &store, 7_000);
                    assert_eq!(parse_manifest(&store.manifest(&dir_of(&store, PSP), MANIFEST).unwrap().unwrap()).unwrap().files.len(), all.len(), "{what}");
                }
                let report = restore(phone.path(), &known, &store, 8_000);
                assert!(report.failed == 0 && report.conflicts.is_empty() && report.trouble.is_none(), "{what}: {report:?}");
                assert_eq!(there(phone.path()), all.len(), "{what}");
                assert_eq!(read(phone.path(), &font).as_deref(), Some(&b"my font"[..]), "{what}");
                assert!(!is_ready(phone.path(), PSP).unwrap(), "{what}");
            }
        }
        assert!(halves > 0, "no step cut it in the middle");
    }

    /// What is ready can't be looked at: that is no "nothing there". It stays, and the game waits until it is in.
    #[test]
    fn a_restore_that_cannot_be_looked_at_is_kept_and_finished_later() {
        let d = folder();
        let (ready, aside) = (d.path().join(READY), d.path().join("aside"));
        let (save, moment) = (format!("saves/{ZELDA}/Zelda.srm"), format!("states/{ZELDA}/Zelda.pstate.auto.z"));
        write(&ready.join(ZELDA), "saves/Zelda.srm", b"saved", 1_000);
        write(&ready.join(ZELDA), "states/Zelda.pstate.auto.z", b"moment", 1_000);
        // The whole folder: a file where it should be answers with "not a folder".
        std::fs::rename(&ready, &aside).unwrap();
        std::fs::write(&ready, "").unwrap();
        assert!(try_lock_game(d.path(), ZELDA).is_err(), "it starts without knowing whether its saves are waiting");
        std::fs::remove_file(&ready).unwrap();
        std::fs::rename(&aside, &ready).unwrap();
        // One of the two folders in it: a link to itself answers with "too many links".
        let saves = ready.join(ZELDA).join("saves");
        std::fs::rename(&saves, &aside).unwrap();
        std::os::unix::fs::symlink(&saves, &saves).unwrap();
        assert!(try_lock_game(d.path(), ZELDA).is_err());
        assert!(std::fs::symlink_metadata(&saves).is_ok(), "removed without a look into it");
        std::fs::remove_file(&saves).unwrap();
        std::fs::rename(&aside, &saves).unwrap();
        assert!(try_lock_game(d.path(), ZELDA).unwrap().is_some());
        assert_eq!((read(d.path(), &save).as_deref(), read(d.path(), &moment).as_deref()), (Some(&b"saved"[..]), Some(&b"moment"[..])));
        assert!(!is_ready(d.path(), ZELDA).unwrap());
    }

    #[test]
    fn a_file_that_does_not_match_its_list_stops_that_games_restore_and_nothing_stays_behind() {
        let (phone, shared) = (played(), folder());
        let store = Dir::new(shared.path());
        copy_games(phone.path(), &known(), None, &store, 5_000);
        std::fs::write(store.root.join(dir_of(&store, ZELDA)).join("states/Zelda.pstate1"), b"slo").unwrap();
        let fresh = tempfile::tempdir().unwrap();
        let report = restore(fresh.path(), &known(), &store, 6_000);
        assert_eq!((report.restored_games, report.failed), (1, 1), "Mario comes back, Zelda is refused: {report:?}");
        assert!(read(fresh.path(), &format!("saves/{ZELDA}/Zelda.srm")).is_none(), "not half of a game");
        assert!(!fresh.path().join("copy-restore.part").exists());
    }

    #[test]
    fn a_list_with_names_that_lead_outside_is_refused() {
        let shared = folder();
        let store = Dir::new(shared.path());
        let dir = format!("Evil [{ZELDA}]");
        let manifest = CopyManifest {
            format: 1,
            app: "pocket-ui".into(),
            key: ZELDA.into(),
            files: [("saves/../../escape".to_string(), FileInfo::default())].into(),
            ..Default::default()
        };
        store.put_manifest(&dir, MANIFEST, &serde_json::to_string(&manifest).unwrap()).unwrap();
        let fresh = tempfile::tempdir().unwrap();
        let report = restore(fresh.path(), &known(), &store, 1);
        assert_eq!((report.restored_games, report.unreadable), (0, 1));
    }

    #[test]
    fn games_whose_documents_are_not_copied_into_the_app_are_copied_the_same() {
        // A CHD or disc image that Android hands over as a document: the game's key is its document's identity and the
        // saves live in the same two folders; the copy never looks at the game's own file.
        let phone = tempfile::tempdir().unwrap();
        let key = "0123456789abcdef";
        write(phone.path(), &format!("saves/{key}/Wild Arms XF (USA).srm"), b"memory card", 100);
        write(phone.path(), &format!("states/{key}/Wild Arms XF (USA).pstate.auto.z"), b"psp moment", 200);
        std::fs::create_dir_all(phone.path().join(format!("direct-content/{key}"))).unwrap();
        std::fs::write(phone.path().join(format!("direct-content/{key}/source.json")), b"{}").unwrap();
        let games = vec![Known { key: key.into(), system: "psp".into(), file: "Wild Arms XF (USA).chd".into(), title: "Wild Arms XF".into(), core: String::new() }];
        let shared = folder();
        let store = Dir::new(shared.path());
        let report = copy_games(phone.path(), &games, None, &store, 1_000);
        assert_eq!((report.copied_games, report.copied_files), (1, 2), "{report:?}");
        let names: Vec<String> = store.games().unwrap();
        assert_eq!(names, vec![format!("Wild Arms XF [{key}]")]);
        assert!(!store.root.join(&names[0]).join("direct-content").exists() && !store.root.join(&names[0]).join("source.json").exists());
    }

    #[test]
    fn the_start_sees_what_was_not_copied_from_the_files_alone() {
        let (phone, shared) = (played(), folder());
        let store = Dir::new(shared.path());
        assert_eq!(stale(phone.path()).len(), 2, "never copied");
        mark_pending(phone.path(), ZELDA).unwrap();
        assert!(mark_pending(phone.path(), "../escape").is_err());
        assert_eq!(pending(phone.path()), vec![ZELDA.to_string()]);
        copy_games(phone.path(), &known(), None, &store, 5_000);
        clear_pending(phone.path(), &[ZELDA.to_string()]).unwrap();
        assert!(stale(phone.path()).is_empty() && pending(phone.path()).is_empty());
        write(phone.path(), &format!("states/{MARIO}/Mario.pstate.auto.z"), b"world 5", 9_000);
        assert_eq!(stale(phone.path()), vec![MARIO.to_string()]);
    }

    #[test]
    fn folder_names_hold_the_key_and_no_character_a_provider_refuses() {
        let name = dir_name(ZELDA, "AC/DC: [Live] \"x\"?");
        assert_eq!(name, format!("AC_DC_ _Live_ _x__ [{ZELDA}]"));
        assert_eq!(key_of_dir(&name), Some(ZELDA));
        assert_eq!(dir_name(ZELDA, "  "), format!("Game [{ZELDA}]"));
        assert_eq!(key_of_dir("Zelda"), None);
        assert_eq!(key_of_dir("Zelda [nothex000000000a]"), None);
    }

    #[test]
    fn replacement_teardown_releases_parked_gl_thread_game_lock_for_immediate_relaunch() {
        use std::collections::VecDeque;
        use std::sync::{
            atomic::{AtomicBool, Ordering},
            Arc, Condvar, Mutex,
        };
        use std::time::Duration;

        let data = tempfile::tempdir().unwrap();
        let queue = Arc::new((Mutex::new((VecDeque::<Box<dyn FnOnce() + Send>>::new(), false)), Condvar::new()));
        let alive = Arc::new(AtomicBool::new(false));
        let locked_ready = Arc::new((Mutex::new(false), Condvar::new()));

        // Thread 1 models a parked GLSurfaceView GLThread holding the per-game flock in its thread-local Player.
        let q1 = Arc::clone(&queue);
        let alive1 = Arc::clone(&alive);
        let ready1 = Arc::clone(&locked_ready);
        let data1 = data.path().to_path_buf();
        let gl1 = std::thread::spawn(move || {
            let mut slot: Option<GameLock> = Some(try_lock_game(&data1, ZELDA).unwrap().expect("initial player acquires game lock"));
            alive1.store(true, Ordering::Release);
            {
                let (m, cv) = &*ready1;
                *m.lock().unwrap() = true;
                cv.notify_all();
            }
            loop {
                let job = {
                    let (m, cv) = &*q1;
                    let mut guard = m.lock().unwrap();
                    while guard.0.is_empty() && !guard.1 {
                        guard = cv.wait(guard).unwrap();
                    }
                    if let Some(job) = guard.0.pop_front() {
                        Some(job)
                    } else if guard.1 {
                        None
                    } else {
                        continue;
                    }
                };
                match job {
                    Some(job) => {
                        // Simulate nativeStop(): drop thread-local GameLock, clear alive flag, mark pending copy.
                        drop(slot.take());
                        alive1.store(false, Ordering::Release);
                        mark_pending(&data1, ZELDA).unwrap();
                        job();
                    }
                    None => break,
                }
            }
        });

        // Wait until parked GL thread 1 holds the flock.
        {
            let (m, cv) = &*locked_ready;
            let mut started = m.lock().unwrap();
            while !*started {
                started = cv.wait(started).unwrap();
            }
        }
        assert!(alive.load(Ordering::Acquire));

        // While background PlayerActivity #1 is still parked, a second launch of the same game hits RESTORE_RUNNING (Ok(None)).
        assert!(
            try_lock_game(data.path(), ZELDA).unwrap().is_none(),
            "parked background player must block duplicate lock acquisition before teardown"
        );

        // Replacement PlayerActivity #2 queues nativeStop onto parked GL thread 1 and waits for teardown.
        let done = Arc::new((Mutex::new(false), Condvar::new()));
        let done_signal = Arc::clone(&done);
        {
            let (m, cv) = &*queue;
            m.lock().unwrap().0.push_back(Box::new(move || {
                let (dm, dcv) = &*done_signal;
                *dm.lock().unwrap() = true;
                dcv.notify_all();
            }));
            cv.notify_all();
        }
        {
            let (dm, dcv) = &*done;
            let mut finished = dm.lock().unwrap();
            let (guard, timeout) = dcv.wait_timeout_while(finished, Duration::from_secs(2), |done| !*done).unwrap();
            finished = guard;
            assert!(!timeout.timed_out() && *finished, "parked GL thread must complete teardown promptly");
        }
        assert!(!alive.load(Ordering::Acquire), "PLAYER_ALIVE must be false once teardown finishes");

        // Thread 2 (replacement PlayerActivity #2's GL thread) now immediately acquires the same game's flock.
        let data2 = data.path().to_path_buf();
        let gl2 = std::thread::spawn(move || lock_game(&data2, ZELDA, Duration::ZERO).unwrap());
        let replacement_lock = gl2.join().unwrap();
        assert!(replacement_lock.is_some(), "replacement launch must immediately acquire GameLock without RESTORE_RUNNING");
        assert_eq!(pending(data.path()), vec![ZELDA.to_string()]);

        {
            let (m, cv) = &*queue;
            m.lock().unwrap().1 = true;
            cv.notify_all();
        }
        gl1.join().unwrap();
    }

    /// Both folders a copy brings are looked at before the first one moves in: whatever of the phone's lies in either of
    /// them, also a kept moment, a mark or a private file, nothing comes and nothing moves. The game's lock stops it too.
    #[test]
    fn the_folder_copy_fills_only_empty_places() {
        let shared = folder();
        let store = Dir::new(shared.path());
        let phone = played();
        assert!(copy_games(phone.path(), &known(), None, &store, 5_000).trouble.is_none());
        let of = |data: &Path| {
            let mut all: Vec<(PathBuf, Vec<u8>)> = Vec::new();
            for folder in FOLDERS {
                let dir = data.join(folder).join(ZELDA);
                all.extend(inventory(&dir).unwrap().into_iter().filter(|e| e.kind == EntryKind::File).map(|e| (Path::new(folder).join(&e.path), std::fs::read(dir.join(&e.path)).unwrap())));
            }
            all.sort();
            all
        };
        let whole = of(phone.path());
        assert_eq!(whole.len(), 4);
        // Free, and with the empty folders that a start makes.
        for start in [false, true] {
            let d = folder();
            if start {
                for f in FOLDERS {
                    std::fs::create_dir_all(d.path().join(f).join(ZELDA).join("inner")).unwrap();
                }
            }
            restore(d.path(), &known(), &store, 6_000);
            assert!(of(d.path()) == whole, "started {start}");
        }
        for name in ["saves/{}/theirs.txt", "states/{}/Zelda.pstate.auto.z.kept", "states/{}/Zelda.pstate.auto.z.held", "states/{}/.pui-zelda.new", "states/{}/.pui-empty/rest", "saves/{}/PSP/x"] {
            let d = folder();
            let name = name.replace("{}", ZELDA);
            write(d.path(), &name, b"the phone's", 100);
            let before = of(d.path());
            let report = restore(d.path(), &known(), &store, 6_000);
            assert!(of(d.path()) == before, "{name}: {report:?}");
            assert!(!d.path().join("copy-restore.part").exists());
            // Straight to the last step: no look before it has kept this phone's files from sight.
            let dir = dir_of(&store, ZELDA);
            let manifest: CopyManifest = serde_json::from_str(&store.manifest(&dir, MANIFEST).unwrap().unwrap()).unwrap();
            assert!(bring_back(d.path(), &store, &dir, ZELDA, &manifest).is_err(), "{name}");
            assert!(of(d.path()) == before, "{name}");
        }
        let d = folder();
        let _playing = try_lock_game(d.path(), ZELDA).unwrap().unwrap();
        restore(d.path(), &known(), &store, 6_000);
        assert!(of(d.path()).is_empty(), "a game that runs gets no files");
    }

    /// The mark is only true for the file beside it, and private files say nothing to anybody else: no copy has them.
    #[test]
    fn private_names_never_leave() {
        let phone = played();
        for name in ["Zelda.pstate.auto.z.held", ".pui-0123456789abcdef-1.new", ".pui-empty/notes.txt", ".pui-empty/a/b.srm"] {
            write(phone.path(), &format!("states/{ZELDA}/{name}"), b"private", 100);
        }
        let shared = folder();
        let store = Dir::new(shared.path());
        copy_games(phone.path(), &known(), None, &store, 5_000);
        let all = inventory(&store.root).unwrap();
        assert!(all.iter().any(|e| e.path.to_string_lossy().contains("Zelda.pstate.auto.z")));
        for e in all {
            let path = e.path.to_string_lossy().into_owned();
            assert!(!path.contains(".held") && !path.contains(".pui-"), "it left the device: {path}");
        }
    }


    /// A copy of an older version has a game's private files and the mark in it. They were only true beside the files of that
    /// time: the saves come back without them.
    #[test]
    fn private_files_of_an_older_copy_stay_in_it() {
        let phone = played();
        let folder = folder();
        let store = Dir::new(folder.path());
        assert!(copy_games(phone.path(), &known(), None, &store, 10_000).trouble.is_none());
        let dir = dir_of(&store, ZELDA);
        let private = ["states/Zelda.pstate.auto.z.held".to_string(), "states/.PUI-empty/a.srm".to_string(), "saves/.pui-0123456789abcdef-1.new".to_string()];
        for name in [MANIFEST, MANIFEST_NEXT] {
            let Ok(Some(text)) = store.manifest(&dir, name) else { continue };
            let mut list: CopyManifest = serde_json::from_str(&text).unwrap();
            for rel in &private {
                let from = phone.path().join("private");
                std::fs::write(&from, b"private").unwrap();
                store.put(&dir, rel, &from).unwrap();
                list.files.insert(rel.clone(), FileInfo { size: 7, sha: sha256(&from).unwrap(), ..list.files.values().next().unwrap().clone() });
            }
            store.put_manifest(&dir, name, &serde_json::to_string(&list).unwrap()).unwrap();
        }
        let fresh = tempfile::tempdir().unwrap();
        let report = restore(fresh.path(), &known(), &store, 11_000);
        assert_eq!((report.restored_games, report.failed, report.unreadable), (2, 0, 0), "{report:?}");
        // Every file there is: the list of a game's own files leaves them out by itself.
        let there = crate::moments::tests::locks::all(&[&fresh.path().join("saves"), &fresh.path().join("states")]);
        let names: Vec<_> = there.iter().map(|f| f.0.strip_prefix(fresh.path()).unwrap()).collect();
        assert!(names.len() == 5 && !names.iter().any(|n| crate::moments::outside::is_private(n)), "{names:?}");
    }
}
