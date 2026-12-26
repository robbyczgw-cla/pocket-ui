//! Saves out of the Android app and back (Settings → Saves; docs/ANDROID-MVP.md, "Saves out and back").
//!
//! The app's saves are private to it: `saves/<key>/` (what the game itself saves) and `states/<key>/` (moments, slots and
//! their pictures), `<key>` being the game's identity in the chosen folder (`ui::game_key`). Android removes them with
//! the app. A backup is one zip the player puts where they like: those two folders as they are, and
//! [`MANIFEST`], which says what each key was (console and file name) and when each file was written.
//!
//! Android's side only moves bytes (`PocketBase.exportSaves`, `importSaves`); what goes in, what comes back and where
//! it lands is decided here, so it is tested on Linux:
//! - [`export_plan`]: every file of every game that has any.
//! - [`read_backup`]: what a picked zip holds. A game is found again by its key, or, on another phone or card where the
//!   folder's identity differs, by console and file name when exactly one game here fits. Otherwise it keeps its key and
//!   waits for its folder.
//! - [`Backup::plan`]: a game without saves here gets the backup's. A game that has saves here keeps them unless the
//!   player says to use the backup's, and then all of that game's files here go first, so two sets never mix.
//! - File times come back as they were: a moment older than the in-game save is not resumed (`frozen`), so their order
//!   has to survive.
//!
//! Names from a zip are data: only `saves/<16 hex>/…` and `states/<16 hex>/…` with plain path parts are taken.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

/// The zip's entry that says what it holds.
pub const MANIFEST: &str = "pocket-ui-saves.json";
/// The manifest's format. A newer one is refused rather than half understood.
pub const FORMAT: u32 = 1;
/// The folders a backup holds, under the app's data.
pub const FOLDERS: [&str; 2] = ["saves", "states"];
const MAX_FILES: usize = 20_000;
/// Entry names a backup's listing may hold (`SaveBackup.list` stops one entry later, counting the manifest).
const MAX_LISTED: usize = 100_000;
const MAX_DEPTH: usize = 8;

pub const NOT_A_BACKUP: &str = "This file is not a pocket-ui save backup.";
pub const NEWER_BACKUP: &str = "This backup was made by a newer pocket-ui. Update the app first.";
pub const EMPTY_BACKUP: &str = "This backup holds no saves.";
/// A zip that ends before every file its list names: an export cut off on the way.
pub const INCOMPLETE_BACKUP: &str = "This backup is incomplete and was not used. Nothing was changed.";
pub const NOTHING_YET: &str = "No saves yet. They appear here after you have played.";

/// A game of the library under one of its keys (Game Boy games have a second one for the other core).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Known {
    pub key: String,
    pub system: String,
    /// The game's file name in its folder.
    pub file: String,
    pub title: String,
    /// "" or the other core's name: its saves are kept apart.
    pub core: String,
}

#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct GameEntry {
    pub key: String,
    pub system: String,
    pub file: String,
    pub title: String,
    pub core: String,
}

#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Manifest {
    pub format: u32,
    pub app: String,
    /// Unix seconds.
    pub made: u64,
    pub games: Vec<GameEntry>,
    /// Each file's time of writing in Unix milliseconds, by its name in the zip.
    pub files: BTreeMap<String, u64>,
}

/// What an export writes: the manifest's text and each file with its name in the zip.
#[derive(Debug, Default)]
pub struct ExportPlan {
    pub manifest: String,
    pub files: Vec<(String, PathBuf)>,
    pub games: usize,
    pub bytes: u64,
}

impl ExportPlan {
    /// For `PocketBase.exportSaves`: `{"manifest": "...", "files": [["saves/…", "/data/…"], …]}`.
    pub fn json(&self) -> String {
        serde_json::json!({
            "manifest": self.manifest,
            "files": self.files.iter().map(|(name, path)| (name.clone(), path.to_string_lossy().into_owned())).collect::<Vec<_>>(),
        })
        .to_string()
    }
}

/// `0123456789abcdef`: a game's folder name.
pub(crate) fn is_key(name: &str) -> bool {
    name.len() == 16 && name.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// A half-written or temporary file: never part of a backup.
pub(crate) fn is_scrap(name: &str) -> bool {
    name.ends_with(".tmp") || name.ends_with(".part") || name.contains(".tmp.")
}

/// Mirrored external PSP memory stick folders, conflict backups, and the private sync manifest
/// under `saves/<key>/`: plugins, HD textures, and conflict archives must not be duplicated into
/// save backups or automatic copies.
fn is_psp_memstick_aux(parts: &[String], name: &str) -> bool {
    name.starts_with(".psp-memstick-")
        || ((matches!(parts, [p] if p == "PSP")
            || matches!(parts, [k, p] if is_key(k) && p == "PSP"))
            && matches!(name, "PLUGINS" | "TEXTURES"))
}

/// Every regular file under `dir`, as path parts below it. Links are not followed.
pub(crate) fn files_under(dir: &Path, parts: &mut Vec<String>, found: &mut Vec<(Vec<String>, PathBuf)>) {
    if parts.len() >= MAX_DEPTH || found.len() >= MAX_FILES {
        return;
    }
    let Ok(read) = std::fs::read_dir(dir) else { return };
    let mut entries: Vec<_> = read.flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let Some(name) = entry.file_name().to_str().map(str::to_string) else { continue };
        if is_psp_memstick_aux(parts, &name) {
            continue;
        }
        let Ok(kind) = entry.file_type() else { continue };
        if kind.is_dir() {
            parts.push(name);
            files_under(&entry.path(), parts, found);
            parts.pop();
        } else if kind.is_file() && !is_scrap(&name) && found.len() < MAX_FILES {
            let mut all = parts.clone();
            all.push(name);
            found.push((all, entry.path()));
        }
    }
}

/// The keys that have at least one file under `saves/` or `states/`, each with its files (zip name, path).
fn saved(data: &Path) -> BTreeMap<String, Vec<(String, PathBuf)>> {
    let mut games: BTreeMap<String, Vec<(String, PathBuf)>> = BTreeMap::new();
    for folder in FOLDERS {
        let Ok(read) = std::fs::read_dir(data.join(folder)) else { continue };
        for entry in read.flatten() {
            let Some(key) = entry.file_name().to_str().map(str::to_string) else { continue };
            if !is_key(&key) || !entry.file_type().is_ok_and(|t| t.is_dir()) {
                continue;
            }
            let mut found = Vec::new();
            files_under(&entry.path(), &mut Vec::new(), &mut found);
            for (parts, path) in found {
                games.entry(key.clone()).or_default().push((format!("{folder}/{key}/{}", parts.join("/")), path));
            }
        }
    }
    games
}

/// How many games have saves here: the Settings row's value.
pub fn games_with_saves(data: &Path) -> usize {
    saved(data).len()
}

pub(crate) fn written_ms(path: &Path) -> u64 {
    std::fs::metadata(path).and_then(|m| m.modified()).ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64)
}

/// Everything a backup of this phone holds. `now` is Unix seconds.
pub fn export_plan(data: &Path, known: &[Known], now: u64) -> ExportPlan {
    let games = saved(data);
    let mut manifest = Manifest { format: FORMAT, app: "pocket-ui".into(), made: now, ..Default::default() };
    let mut plan = ExportPlan { games: games.len(), ..Default::default() };
    for (key, files) in games {
        let entry = known.iter().find(|k| k.key == key).map_or_else(
            || GameEntry { key: key.clone(), ..Default::default() },
            |k| GameEntry { key: key.clone(), system: k.system.clone(), file: k.file.clone(), title: k.title.clone(), core: k.core.clone() },
        );
        manifest.games.push(entry);
        for (name, path) in files {
            manifest.files.insert(name.clone(), written_ms(&path));
            plan.bytes += std::fs::metadata(&path).map_or(0, |m| m.len());
            plan.files.push((name, path));
        }
    }
    plan.manifest = serde_json::to_string_pretty(&manifest).unwrap_or_default();
    plan
}

/// `saves/<key>/a/b.srm` as (folder, key, rest), when every part is a plain name.
fn entry_parts(name: &str) -> Option<(&'static str, &str, &str)> {
    if name.len() > 512 || name.contains(['\\', '\0']) {
        return None;
    }
    let mut parts = name.splitn(3, '/');
    let first = parts.next()?;
    let folder = FOLDERS.into_iter().find(|f| *f == first)?;
    let key = parts.next().filter(|k| is_key(k))?;
    let rest = parts.next()?;
    let plain = |part: &str| !part.is_empty() && part != "." && part != ".." && !is_scrap(part);
    (rest.split('/').count() <= MAX_DEPTH && rest.split('/').all(plain)).then_some((folder, key, rest))
}

/// One file to take out of the zip: its entry, where it goes under the app's data, and its time of writing.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Take {
    pub entry: String,
    pub to: String,
    pub written_ms: u64,
}

/// What a picked zip holds, seen from this phone.
#[derive(Debug, Default)]
pub struct Backup {
    /// Per game of the backup: the key its files go to here, and its files.
    games: BTreeMap<String, Vec<Take>>,
    /// The keys (here) that already have saves on this phone.
    here: BTreeSet<String>,
}

/// What to do with a backup: `PocketBase.importApply` does exactly this.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct ImportPlan {
    pub take: Vec<Take>,
    /// Folders under the app's data that go before the backup's files move in (a game's whole set here).
    pub remove: Vec<String>,
    /// Folders that move in, each as a whole.
    pub place: Vec<String>,
    /// Games that get the backup's saves, and games that keep the phone's.
    pub restored: usize,
    pub kept: usize,
}

impl ImportPlan {
    pub fn json(&self) -> String {
        serde_json::json!({
            "take": self.take.iter().map(|t| serde_json::json!({"entry": t.entry, "to": t.to, "written": t.written_ms})).collect::<Vec<_>>(),
            "remove": self.remove,
            "place": self.place,
        })
        .to_string()
    }
    /// What happened, for the player.
    pub fn sentence(&self) -> String {
        let back = match self.restored {
            0 => String::new(),
            1 => "1 game has its saves back.".to_string(),
            n => format!("{n} games have their saves back."),
        };
        let kept = match self.kept {
            0 => String::new(),
            1 => "1 game kept the saves from this phone.".to_string(),
            n => format!("{n} games kept the saves from this phone."),
        };
        [back, kept].into_iter().filter(|s| !s.is_empty()).collect::<Vec<_>>().join("\n")
    }
}

/// Reads a backup's manifest and entry names. Err is a sentence for the player.
pub fn read_backup(data: &Path, manifest: Option<&str>, names: &[String], known: &[Known]) -> Result<Backup, &'static str> {
    let manifest: Manifest = manifest.and_then(|m| serde_json::from_str(m).ok()).ok_or(NOT_A_BACKUP)?;
    if manifest.app != "pocket-ui" || manifest.format == 0 {
        return Err(NOT_A_BACKUP);
    }
    if manifest.format > FORMAT {
        return Err(NEWER_BACKUP);
    }
    let local: BTreeSet<&str> = known.iter().map(|k| k.key.as_str()).collect();
    let mut by_key: BTreeMap<String, Vec<(String, &'static str, String)>> = BTreeMap::new();
    if names.len() > MAX_LISTED {
        return Err(INCOMPLETE_BACKUP);
    }
    for name in names {
        if let Some((folder, key, rest)) = entry_parts(name) {
            by_key.entry(key.to_string()).or_default().push((name.clone(), folder, rest.to_string()));
        }
    }
    // The manifest is the zip's first entry and lists every file the export wrote: a zip that was cut off between two
    // entries still reads as a zip, but lacks some of them. Such a backup is never used, also not partly: "use the
    // backup's saves" would remove a game's slots here for a backup that lost them.
    let listed: BTreeSet<&str> = names.iter().map(String::as_str).collect();
    if manifest.files.keys().any(|name| entry_parts(name).is_some() && !listed.contains(name.as_str())) {
        return Err(INCOMPLETE_BACKUP);
    }
    if by_key.is_empty() {
        return Err(EMPTY_BACKUP);
    }
    // Where each game of the backup lives here. Its own key first; a key of this phone is never given to two games.
    let mut target: BTreeMap<String, String> = BTreeMap::new();
    let mut taken: BTreeSet<String> = BTreeSet::new();
    for key in by_key.keys().filter(|k| local.contains(k.as_str())) {
        target.insert(key.clone(), key.clone());
        taken.insert(key.clone());
    }
    for key in by_key.keys() {
        if target.contains_key(key) {
            continue;
        }
        let entry = manifest.games.iter().find(|g| &g.key == key);
        let fits: Vec<&Known> = entry
            .filter(|e| !e.system.is_empty() && !e.file.is_empty())
            .map(|e| known.iter().filter(|k| k.system == e.system && k.file == e.file && k.core == e.core).collect())
            .unwrap_or_default();
        let to = match fits.as_slice() {
            [one] if !taken.contains(&one.key) && !by_key.contains_key(&one.key) => one.key.clone(),
            _ => key.clone(),
        };
        taken.insert(to.clone());
        target.insert(key.clone(), to);
    }
    let have = saved(data);
    let mut backup = Backup::default();
    for (key, files) in by_key {
        let to = &target[&key];
        if have.contains_key(to) {
            backup.here.insert(to.clone());
        }
        let takes = files
            .into_iter()
            .map(|(entry, folder, rest)| Take { written_ms: manifest.files.get(&entry).copied().unwrap_or(0), to: format!("{folder}/{to}/{rest}"), entry })
            .collect();
        backup.games.insert(to.clone(), takes);
    }
    Ok(backup)
}

impl Backup {
    /// Games in the backup.
    pub fn games(&self) -> usize {
        self.games.len()
    }
    /// Games of the backup that already have saves on this phone.
    pub fn here(&self) -> usize {
        self.here.len()
    }
    /// `replace`: the backup's saves also for the games that have saves here.
    pub fn plan(&self, replace: bool) -> ImportPlan {
        let mut plan = ImportPlan::default();
        for (key, takes) in &self.games {
            let here = self.here.contains(key);
            if here && !replace {
                plan.kept += 1;
                continue;
            }
            plan.restored += 1;
            if here {
                plan.remove.extend(FOLDERS.iter().map(|f| format!("{f}/{key}")));
            }
            for folder in FOLDERS {
                if takes.iter().any(|t| t.to.starts_with(&format!("{folder}/{key}/"))) {
                    plan.place.push(format!("{folder}/{key}"));
                }
            }
            plan.take.extend(takes.iter().cloned());
        }
        plan
    }
}

// ---- Putting an import in place ------------------------------------------------------------------------------------
//
// `SaveBackup.apply` unpacks every file the plan takes into [`IMPORT_PART`] and answers "unpacked"; nothing of the
// phone's is touched until then. [`commit_import`] then swaps the folders: first the journal ([`IMPORT_JOURNAL`], the
// plan's folders), then each of the phone's folders that goes moves aside into [`IMPORT_OLD`] and the backup's moves in.
// The phone's old folders are removed only when every new one is in place. A failure on the way moves everything back;
// a kill on the way is finished at the next start ([`recover_import`]): the backup's files were all there before the
// journal was written, so the import the player asked for completes and no game is left without saves.

/// Where an import's files wait beside the saves until all of them are there.
pub const IMPORT_PART: &str = "import.part";
/// The phone's folders an import replaces, kept until the backup's are all in place.
pub const IMPORT_OLD: &str = "import.old";
/// Written when every file is unpacked and before anything of the phone's moves: from here on the import completes.
pub const IMPORT_JOURNAL: &str = "import.commit";
/// The phone's own folders a game played over before an interrupted import was finished: never removed by pocket-ui.
pub const IMPORT_KEPT: &str = "import.kept";
/// Held while an import is put in place or finished: the Mobile and Handheld views are two processes.
const IMPORT_LOCK: &str = "import.lock";

/// Runs `work` while this process holds the import lock (waits for the other view's).
fn locked<T>(data: &Path, work: impl FnOnce() -> std::io::Result<T>) -> std::io::Result<T> {
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(data.join(IMPORT_LOCK))?;
    #[cfg(unix)]
    let file = crate::fsutil::FlockGuard::wait(file)?;
    let result = work();
    drop(file);
    result
}

/// On the disk before the next step: a power cut must not undo a move the journal already counts as done.
fn sync_dir(dir: &Path) -> std::io::Result<()> {
    std::fs::File::open(dir)?.sync_all()
}

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
#[serde(default)]
struct Journal {
    remove: Vec<String>,
    place: Vec<String>,
    /// This import's own folder under [`IMPORT_KEPT`].
    id: u64,
}

/// The file steps of putting an import in place; the tests make each of them fail in turn.
trait Steps {
    fn rename(&mut self, from: &Path, to: &Path) -> std::io::Result<()>;
    /// A folder and what is in it; one that is not there is fine.
    fn remove(&mut self, path: &Path) -> std::io::Result<()>;
    fn make_dirs(&mut self, path: &Path) -> std::io::Result<()>;
    /// Whole or not at all, and on the disk when it returns.
    fn write(&mut self, path: &Path, bytes: &[u8]) -> std::io::Result<()>;
    fn sync(&mut self, dir: &Path) -> std::io::Result<()>;
}

/// The real steps, below the app's files (`root`): nothing above it is opened (Android forbids that).
struct Disk {
    root: PathBuf,
}
impl Steps for Disk {
    fn rename(&mut self, from: &Path, to: &Path) -> std::io::Result<()> {
        std::fs::rename(from, to)?;
        for dir in [from.parent(), to.parent()].into_iter().flatten() {
            sync_dir(dir)?;
        }
        Ok(())
    }
    fn remove(&mut self, path: &Path) -> std::io::Result<()> {
        let gone = if path.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
        match gone {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e),
            _ => Ok(()),
        }
    }
    fn make_dirs(&mut self, path: &Path) -> std::io::Result<()> {
        if path.is_dir() {
            return Ok(());
        }
        std::fs::create_dir_all(path)?;
        // The new folder's own entry, up to the app's files: a move into it is only as lasting as the folder.
        for d in path.ancestors().skip(1).take_while(|d| d.starts_with(&self.root)) {
            sync_dir(d)?;
        }
        Ok(())
    }
    fn write(&mut self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
        crate::fsutil::write_atomic(path, bytes)
    }
    fn sync(&mut self, dir: &Path) -> std::io::Result<()> {
        sync_dir(dir)
    }
}

/// `saves/<16 hex>` or `states/<16 hex>`, and nothing else.
fn is_game_folder(name: &str) -> bool {
    name.split_once('/').is_some_and(|(folder, key)| FOLDERS.contains(&folder) && is_key(key))
}

fn invalid(why: &str) -> std::io::Error {
    std::io::Error::new(std::io::ErrorKind::InvalidData, why.to_string())
}

impl Journal {
    /// Every folder the import touches, each once, in the plan's order.
    fn touched(&self) -> Vec<&String> {
        let mut seen = BTreeSet::new();
        self.remove.iter().chain(&self.place).filter(|n| seen.insert(n.as_str())).collect()
    }
}

/// A save folder with something in it (a start makes empty ones).
fn has_files(dir: &Path) -> bool {
    let mut files = Vec::new();
    files_under(dir, &mut Vec::new(), &mut files);
    !files.is_empty()
}

/// Moves the phone's folders aside and the backup's in. Repeatable: a step done before a kill is not done again.
fn forward(data: &Path, journal: &Journal, steps: &mut dyn Steps) -> std::io::Result<()> {
    let (part, old) = (data.join(IMPORT_PART), data.join(IMPORT_OLD));
    for name in journal.touched() {
        let (here, aside, new) = (data.join(name), old.join(name), part.join(name));
        let kept = data.join(IMPORT_KEPT).join(journal.id.to_string()).join(name);
        if kept.exists() {
            // Decided before a kill: what a game saved here meanwhile stays, the backup's copy of it goes.
            steps.remove(&new)?;
            continue;
        }
        let placed = journal.place.contains(name) && !new.exists();
        if !here.exists() || placed {
            continue;
        }
        if aside.exists() {
            if !has_files(&here) {
                // Only folders, as a game's start makes them: nothing in them to keep.
                steps.remove(&here)?;
            } else {
                // A game was played before the import was finished: what it saved is newer than both, so it stays.
                // The phone's own earlier saves of it are kept (never removed), then the backup's copy of it goes.
                steps.make_dirs(kept.parent().unwrap_or(data))?;
                steps.rename(&aside, &kept)?;
                steps.remove(&new)?;
            }
            continue;
        }
        steps.make_dirs(aside.parent().unwrap_or(&old))?;
        steps.rename(&here, &aside)?;
    }
    for name in &journal.place {
        let (here, new, aside) = (data.join(name), part.join(name), old.join(name));
        if new.exists() {
            steps.make_dirs(here.parent().unwrap_or(data))?;
            steps.rename(&new, &here)?;
        } else if aside.exists() && !has_files(&here) {
            // The backup's copy of this folder is gone (it should never be; a placed one always has files): the phone's
            // own comes back, never nothing.
            steps.remove(&here)?;
            steps.rename(&aside, &here)?;
        }
    }
    Ok(())
}

/// Undoes [`forward`] in the same run: the backup's folders back into the part, the phone's back where they were.
fn backward(data: &Path, journal: &Journal, steps: &mut dyn Steps) -> std::io::Result<()> {
    let (part, old) = (data.join(IMPORT_PART), data.join(IMPORT_OLD));
    for name in &journal.place {
        let (here, new) = (data.join(name), part.join(name));
        if here.exists() && !new.exists() {
            steps.make_dirs(new.parent().unwrap_or(&part))?;
            steps.rename(&here, &new)?;
        }
    }
    for name in journal.touched() {
        let (here, aside) = (data.join(name), old.join(name));
        if aside.exists() {
            if here.exists() {
                return Err(invalid("a folder is in the way of the phone's saves"));
            }
            steps.rename(&aside, &here)?;
        }
    }
    Ok(())
}

/// The journal goes first (from then on nothing is undone at a start), the rest is tidying.
fn finish(data: &Path, steps: &mut dyn Steps) -> std::io::Result<()> {
    steps.remove(&data.join(IMPORT_JOURNAL))?;
    // The journal's end reaches the disk before the phone's old folders go.
    steps.sync(data)?;
    for scrap in [IMPORT_OLD, IMPORT_PART] {
        if let Err(e) = steps.remove(&data.join(scrap)) {
            eprintln!("saves import: {scrap} not removed: {e}");
        }
    }
    Ok(())
}

fn commit_with(data: &Path, plan: &ImportPlan, steps: &mut dyn Steps) -> std::io::Result<()> {
    if data.join(IMPORT_JOURNAL).exists() {
        return Err(invalid("an earlier import is not finished"));
    }
    // A name no earlier import's kept folder has (also when the clock went back).
    let mut id = std::time::SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
    while data.join(IMPORT_KEPT).join(id.to_string()).exists() {
        id += 1;
    }
    let journal = Journal { remove: plan.remove.clone(), place: plan.place.clone(), id };
    if let Some(name) = journal.touched().into_iter().find(|n| !is_game_folder(n)) {
        return Err(invalid(&format!("not a game's save folder: {name}")));
    }
    if let Some(name) = journal.place.iter().find(|n| !data.join(IMPORT_PART).join(n).is_dir()) {
        return Err(invalid(&format!("{name} was not unpacked")));
    }
    // Left by an import that finished (its journal is gone): nothing in it is needed.
    steps.remove(&data.join(IMPORT_OLD))?;
    steps.write(&data.join(IMPORT_JOURNAL), &serde_json::to_vec(&journal).unwrap_or_default())?;
    if let Err(e) = forward(data, &journal, steps) {
        // Everything back as it was.
        if backward(data, &journal, steps).is_ok() && steps.remove(&data.join(IMPORT_JOURNAL)).is_ok() {
            let _ = finish(data, steps);
            return Err(e);
        }
        // Not even that: finish the import now rather than leave a game without its saves until the next start.
        forward(data, &journal, steps)?;
    }
    if let Err(e) = finish(data, steps) {
        // Every game has the backup's saves; the next start only tidies.
        eprintln!("saves import: not tidied: {e}");
    }
    Ok(())
}

/// Puts an unpacked import in place (`SaveBackup.apply` answered "unpacked"). On Err the phone's saves are as they were,
/// or, when even moving them back failed, the next start completes the import ([`recover_import`]).
pub fn commit_import(data: &Path, plan: &ImportPlan) -> Result<(), String> {
    locked(data, || commit_with(data, plan, &mut Disk { root: data.to_path_buf() })).map_err(|e| e.to_string())
}

fn recover_with(data: &Path, steps: &mut dyn Steps) -> std::io::Result<()> {
    let journal_path = data.join(IMPORT_JOURNAL);
    match std::fs::read(&journal_path) {
        Ok(bytes) => {
            let journal: Journal = serde_json::from_slice(&bytes).map_err(|e| invalid(&e.to_string()))?;
            if let Some(name) = journal.touched().into_iter().find(|n| !is_game_folder(n)) {
                return Err(invalid(&format!("not a game's save folder: {name}")));
            }
            forward(data, &journal, steps)?;
            finish(data, steps)
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            // No journal: an import that stopped while unpacking changed nothing of the phone's.
            steps.remove(&data.join(IMPORT_OLD))?;
            steps.remove(&data.join(IMPORT_PART))
        }
        Err(e) => Err(e),
    }
}

/// At each start, before any game: finishes an import a kill interrupted, or removes what an unfinished unpacking
/// left. Err leaves everything where it is (the phone's old folders stay in [`IMPORT_OLD`]) for the next start.
pub fn recover_import(data: &Path) -> Result<(), String> {
    if ![IMPORT_JOURNAL, IMPORT_OLD, IMPORT_PART].iter().any(|n| data.join(n).exists()) {
        return Ok(()); // the usual start: no lock file made
    }
    locked(data, || recover_with(data, &mut Disk { root: data.to_path_buf() })).map_err(|e| e.to_string())
}

/// `pocket-ui-saves-2026-11-09.zip`: the name the export suggests (`days` since 1970, local).
pub fn file_name(days: i64) -> String {
    let (y, m, d) = crate::civil_date::civil(days);
    format!("pocket-ui-saves-{y:04}-{m:02}-{d:02}.zip")
}

/// What an export says when it is done.
pub fn exported_sentence(games: usize) -> String {
    if games == 1 { "Backup written: the saves of 1 game.".to_string() } else { format!("Backup written: the saves of {games} games.") }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ZELDA: &str = "00000000000000aa";
    const MARIO: &str = "00000000000000bb";
    const TETRIS: &str = "00000000000000cc";

    /// The other view's process gets the import lock as soon as this one's work is done, also when it failed.
    #[test]
    #[cfg(target_os = "linux")]
    fn the_import_lock_ends_with_the_work() {
        let d = tempfile::tempdir().unwrap();
        let lock = d.path().join(IMPORT_LOCK);
        for fails in [false, true] {
            let inherited = locked(d.path(), || {
                assert!(!crate::testutil::lock_is_free(&lock), "held during the work");
                Ok(crate::testutil::inherited_copy(&lock))
            }).unwrap();
            assert!(crate::testutil::lock_is_free(&lock));
            drop(inherited);
            let mut inherited = None;
            let result = locked(d.path(), || {
                inherited = Some(crate::testutil::inherited_copy(&lock));
                if fails { Err(std::io::Error::other("full")) } else { Ok(()) }
            });
            assert!(result.is_err() == fails && crate::testutil::lock_is_free(&lock));
        }
    }

    fn write(data: &Path, name: &str, bytes: &[u8], written_s: u64) {
        let path = data.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(UNIX_EPOCH + std::time::Duration::from_secs(written_s)).unwrap();
    }
    fn known(key: &str, system: &str, file: &str) -> Known {
        Known { key: key.into(), system: system.into(), file: file.into(), title: file.into(), core: String::new() }
    }
    /// A phone on which Zelda (in-game save, moment, slot with its picture) and Mario (a moment) were played.
    fn played() -> (tempfile::TempDir, Vec<Known>) {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), &format!("saves/{ZELDA}/Zelda.srm"), b"hearts", 1_000);
        write(d.path(), &format!("states/{ZELDA}/Zelda.pstate.auto.z"), b"moment", 2_000);
        write(d.path(), &format!("states/{ZELDA}/Zelda.pstate1"), b"slot one", 1_500);
        write(d.path(), &format!("states/{ZELDA}/Zelda.pstate1.png"), b"picture", 1_500);
        write(d.path(), &format!("states/{MARIO}/Mario.pstate.auto.z"), b"world 4", 3_000);
        // What a start leaves for a game that was never saved, and what a kill leaves mid-write.
        std::fs::create_dir_all(d.path().join(format!("saves/{TETRIS}"))).unwrap();
        write(d.path(), &format!("states/{MARIO}/Mario.pstate2.tmp"), b"half", 3_000);
        (d, vec![known(ZELDA, "gba", "Zelda.gba"), known(MARIO, "snes", "Mario.sfc"), known(TETRIS, "gb", "Tetris.gb")])
    }
    /// What Android does with a plan, on plain files: `SaveBackup.apply` unpacks into the part, [`commit_import`] swaps.
    fn apply(plan: &ImportPlan, zip: &BTreeMap<String, Vec<u8>>, to: &Path) {
        unpack(plan, zip, to);
        commit_import(to, plan).unwrap();
    }
    fn unpack(plan: &ImportPlan, zip: &BTreeMap<String, Vec<u8>>, to: &Path) {
        let part = to.join(IMPORT_PART);
        for take in &plan.take {
            let path = part.join(&take.to);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, &zip[&take.entry]).unwrap();
            std::fs::File::options().write(true).open(&path).unwrap().set_modified(UNIX_EPOCH + std::time::Duration::from_millis(take.written_ms)).unwrap();
        }
    }
    /// The zip an export of `data` makes: every planned file by its name, and the manifest.
    fn zipped(data: &Path, games: &[Known]) -> (String, BTreeMap<String, Vec<u8>>) {
        let plan = export_plan(data, games, 1_762_000_000);
        (plan.manifest.clone(), plan.files.iter().map(|(name, path)| (name.clone(), std::fs::read(path).unwrap())).collect())
    }
    fn names(zip: &BTreeMap<String, Vec<u8>>) -> Vec<String> {
        zip.keys().cloned().collect()
    }
    fn read(data: &Path, name: &str) -> Option<Vec<u8>> {
        std::fs::read(data.join(name)).ok()
    }

    #[test]
    fn saves_survive_uninstalling_the_app_when_they_were_exported_and_imported() {
        let (phone, games) = played();
        let (manifest, zip) = zipped(phone.path(), &games);
        assert_eq!(games_with_saves(phone.path()), 2, "Zelda and Mario have saves; Tetris was only started");
        // Uninstalled and installed again: nothing is left, the same folder is chosen again.
        let fresh = tempfile::tempdir().unwrap();
        let backup = read_backup(fresh.path(), Some(&manifest), &names(&zip), &games).unwrap();
        assert_eq!((backup.games(), backup.here()), (2, 0));
        let plan = backup.plan(false);
        apply(&plan, &zip, fresh.path());
        assert_eq!(plan.sentence(), "2 games have their saves back.");
        for (name, bytes) in [
            (format!("saves/{ZELDA}/Zelda.srm"), &b"hearts"[..]),
            (format!("states/{ZELDA}/Zelda.pstate.auto.z"), b"moment"),
            (format!("states/{ZELDA}/Zelda.pstate1"), b"slot one"),
            (format!("states/{ZELDA}/Zelda.pstate1.png"), b"picture"),
            (format!("states/{MARIO}/Mario.pstate.auto.z"), b"world 4"),
        ] {
            assert_eq!(read(fresh.path(), &name).as_deref(), Some(bytes), "{name}");
        }
        assert!(!fresh.path().join(format!("states/{MARIO}/Mario.pstate2.tmp")).exists(), "a half-written file is not a save");
        assert!(!fresh.path().join("import.part").exists());
    }

    /// An export killed between two entries (the zip's order: manifest, then each file) still
    /// reads as a zip. Cut at every such point, the backup is refused, so "use the backup's saves" never takes this
    /// phone's slots away for a backup that lost them.
    #[test]
    fn an_export_cut_between_two_files_never_replaces_the_phones_saves() {
        let (phone, games) = played();
        let (manifest, zip) = zipped(phone.path(), &games);
        let plan = export_plan(phone.path(), &games, 1_762_000_000);
        let order: Vec<String> = plan.files.iter().map(|(name, _)| name.clone()).collect();
        assert!(order.len() >= 4, "{order:?}");
        let before = snapshot(phone.path());
        for cut in 0..order.len() {
            let got = read_backup(phone.path(), Some(&manifest), &order[..cut], &games);
            assert_eq!(got.err(), Some(INCOMPLETE_BACKUP), "cut after {cut} of {} files", order.len());
        }
        // Whole, the same backup is used.
        let whole = read_backup(phone.path(), Some(&manifest), &names(&zip), &games).unwrap();
        apply(&whole.plan(true), &zip, phone.path());
        assert_eq!(snapshot(phone.path()), before, "the phone's own backup put back changes nothing");
    }

    #[test]
    fn a_moment_stays_newer_than_the_in_game_save_it_was_made_after() {
        // `frozen` doesn't go back to a moment that is older than the in-game save: their order has to come back too.
        let (phone, games) = played();
        let (manifest, zip) = zipped(phone.path(), &games);
        let fresh = tempfile::tempdir().unwrap();
        apply(&read_backup(fresh.path(), Some(&manifest), &names(&zip), &games).unwrap().plan(false), &zip, fresh.path());
        let at = |name: String| std::fs::metadata(fresh.path().join(name)).unwrap().modified().unwrap().duration_since(UNIX_EPOCH).unwrap().as_secs();
        assert_eq!(at(format!("saves/{ZELDA}/Zelda.srm")), 1_000);
        assert_eq!(at(format!("states/{ZELDA}/Zelda.pstate.auto.z")), 2_000);
    }

    #[test]
    fn a_game_played_since_keeps_its_saves_unless_the_player_takes_the_backups() {
        let (phone, games) = played();
        let (manifest, zip) = zipped(phone.path(), &games);
        // Installed again, and Zelda was played for a while before the backup was remembered.
        let later = tempfile::tempdir().unwrap();
        write(later.path(), &format!("saves/{ZELDA}/Zelda.srm"), b"new hearts", 9_000);
        write(later.path(), &format!("states/{ZELDA}/Zelda.pstate3"), b"new slot", 9_000);
        let backup = read_backup(later.path(), Some(&manifest), &names(&zip), &games).unwrap();
        assert_eq!((backup.games(), backup.here()), (2, 1), "the page asks about the one game");
        let keep = backup.plan(false);
        assert_eq!((keep.restored, keep.kept), (1, 1));
        assert_eq!(keep.sentence(), "1 game has its saves back.\n1 game kept the saves from this phone.");
        apply(&keep, &zip, later.path());
        assert_eq!(read(later.path(), &format!("saves/{ZELDA}/Zelda.srm")).as_deref(), Some(&b"new hearts"[..]), "what was played since is not overwritten");
        assert_eq!(read(later.path(), &format!("states/{MARIO}/Mario.pstate.auto.z")).as_deref(), Some(&b"world 4"[..]));
        assert!(read(later.path(), &format!("states/{ZELDA}/Zelda.pstate1")).is_none(), "no file of the backup is mixed into a game that keeps its own");
        // The other answer: the backup's, whole. Nothing of the phone's set stays beside it.
        let backup = read_backup(later.path(), Some(&manifest), &names(&zip), &games).unwrap();
        let replace = backup.plan(true);
        assert_eq!((replace.restored, replace.kept), (2, 0));
        apply(&replace, &zip, later.path());
        assert_eq!(read(later.path(), &format!("saves/{ZELDA}/Zelda.srm")).as_deref(), Some(&b"hearts"[..]));
        assert_eq!(read(later.path(), &format!("states/{ZELDA}/Zelda.pstate1")).as_deref(), Some(&b"slot one"[..]));
        assert!(read(later.path(), &format!("states/{ZELDA}/Zelda.pstate3")).is_none(), "the phone's newer slot would sit beside an older in-game save");
    }

    #[test]
    fn on_another_phone_a_game_is_found_again_by_its_console_and_file_name() {
        let (phone, games) = played();
        let (manifest, zip) = zipped(phone.path(), &games);
        // Another phone: the same files in another folder have other identities there. Mario isn't on it.
        let other = tempfile::tempdir().unwrap();
        let there = vec![known("11111111111111aa", "gba", "Zelda.gba"), known("11111111111111dd", "nes", "Zelda.gba")];
        let backup = read_backup(other.path(), Some(&manifest), &names(&zip), &there).unwrap();
        apply(&backup.plan(false), &zip, other.path());
        assert_eq!(read(other.path(), "saves/11111111111111aa/Zelda.srm").as_deref(), Some(&b"hearts"[..]), "Zelda's saves are under the key it has here");
        assert_eq!(read(other.path(), "states/11111111111111aa/Zelda.pstate1").as_deref(), Some(&b"slot one"[..]));
        assert!(!other.path().join("saves/11111111111111dd").exists(), "a file of the same name on another console is another game");
        assert_eq!(read(other.path(), &format!("states/{MARIO}/Mario.pstate.auto.z")).as_deref(), Some(&b"world 4"[..]), "a game that isn't here yet waits under its own key");
        // Two games here with that name on that console: nobody can say which, so it waits too.
        let twins = tempfile::tempdir().unwrap();
        let two = vec![known("11111111111111aa", "gba", "Zelda.gba"), known("22222222222222aa", "gba", "Zelda.gba")];
        apply(&read_backup(twins.path(), Some(&manifest), &names(&zip), &two).unwrap().plan(false), &zip, twins.path());
        assert!(twins.path().join(format!("saves/{ZELDA}/Zelda.srm")).exists());
        assert!(!twins.path().join("saves/11111111111111aa").exists() && !twins.path().join("saves/22222222222222aa").exists());
    }

    #[test]
    fn the_other_game_boy_cores_saves_stay_apart() {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), &format!("saves/{ZELDA}/Tetris.srm"), b"mgba", 1_000);
        write(d.path(), &format!("saves/{MARIO}/Tetris.srm"), b"gambatte", 1_000);
        let here = vec![known(ZELDA, "gb", "Tetris.gb"), Known { core: "gambatte".into(), ..known(MARIO, "gb", "Tetris.gb") }];
        let (manifest, zip) = zipped(d.path(), &here);
        let other = tempfile::tempdir().unwrap();
        let there = vec![known("11111111111111aa", "gb", "Tetris.gb"), Known { core: "gambatte".into(), ..known("11111111111111bb", "gb", "Tetris.gb") }];
        apply(&read_backup(other.path(), Some(&manifest), &names(&zip), &there).unwrap().plan(false), &zip, other.path());
        assert_eq!(read(other.path(), "saves/11111111111111aa/Tetris.srm").as_deref(), Some(&b"mgba"[..]));
        assert_eq!(read(other.path(), "saves/11111111111111bb/Tetris.srm").as_deref(), Some(&b"gambatte"[..]));
    }

    #[test]
    fn a_zip_cannot_write_outside_the_two_save_folders() {
        let manifest = serde_json::to_string(&Manifest { format: FORMAT, app: "pocket-ui".into(), ..Default::default() }).unwrap();
        let wicked: Vec<String> = [
            "saves/00000000000000aa/../../launcher.json",
            "saves/00000000000000aa/../00000000000000bb/x.srm",
            "/data/data/xyz.pocketui.app/files/launcher.json",
            "states/../launcher.json",
            "launcher.json",
            "content/00000000000000aa/game.gba",
            "saves/not-a-key/x.srm",
            "saves/00000000000000AA/x.srm",
            "saves/00000000000000aa/",
            "saves/00000000000000aa/a\\..\\b",
            "saves/00000000000000aa//x.srm",
            "saves/00000000000000aa/./x.srm",
            "saves/00000000000000aa/good.srm",
        ]
        .map(String::from)
        .to_vec();
        let d = tempfile::tempdir().unwrap();
        let plan = read_backup(d.path(), Some(&manifest), &wicked, &[]).unwrap().plan(true);
        assert_eq!(plan.take.iter().map(|t| t.to.as_str()).collect::<Vec<_>>(), ["saves/00000000000000aa/good.srm"]);
        assert_eq!(plan.place, ["saves/00000000000000aa"]);
        assert!(plan.remove.is_empty());
    }

    #[test]
    fn a_file_that_is_no_backup_is_refused_with_a_sentence() {
        let d = tempfile::tempdir().unwrap();
        let some = vec![format!("saves/{ZELDA}/Zelda.srm")];
        assert_eq!(read_backup(d.path(), None, &some, &[]).unwrap_err(), NOT_A_BACKUP, "a zip of something else");
        assert_eq!(read_backup(d.path(), Some("{}"), &some, &[]).unwrap_err(), NOT_A_BACKUP);
        assert_eq!(read_backup(d.path(), Some("not json"), &some, &[]).unwrap_err(), NOT_A_BACKUP);
        assert_eq!(read_backup(d.path(), Some(r#"{"format":2,"app":"pocket-ui"}"#), &some, &[]).unwrap_err(), NEWER_BACKUP);
        assert_eq!(read_backup(d.path(), Some(r#"{"format":1,"app":"pocket-ui"}"#), &[], &[]).unwrap_err(), EMPTY_BACKUP);
        // An export cut off between two entries: the zip reads, but lacks files its list names. It is refused whole,
        // so "use the backup's saves" never removes this phone's slots for a backup that lost them.
        let cut = format!(r#"{{"format":1,"app":"pocket-ui","files":{{"saves/{ZELDA}/Zelda.srm":1,"states/{ZELDA}/Zelda.pstate.1.z":2}}}}"#);
        assert_eq!(read_backup(d.path(), Some(&cut), &some, &[]).unwrap_err(), INCOMPLETE_BACKUP);
        let whole = vec![some[0].clone(), format!("states/{ZELDA}/Zelda.pstate.1.z")];
        assert!(read_backup(d.path(), Some(&cut), &whole, &[]).is_ok(), "the same backup whole is used");
        // A phone nothing was played on has nothing to write, and says so instead of making an empty file.
        assert_eq!(export_plan(d.path(), &[], 0).games, 0);
        assert_eq!(games_with_saves(d.path()), 0);
    }

    #[test]
    fn the_backup_is_named_by_its_day() {
        assert_eq!(file_name(20_401), "pocket-ui-saves-2025-11-09.zip");
        assert_eq!(exported_sentence(1), "Backup written: the saves of 1 game.");
        assert_eq!(exported_sentence(12), "Backup written: the saves of 12 games.");
    }

    /// Every file of every game's folders, by name: what the player would find.
    fn snapshot(data: &Path) -> BTreeMap<String, Vec<u8>> {
        let mut all = BTreeMap::new();
        for folder in FOLDERS {
            let mut found = Vec::new();
            files_under(&data.join(folder), &mut Vec::new(), &mut found);
            for (parts, path) in found {
                all.insert(format!("{folder}/{}", parts.join("/")), std::fs::read(path).unwrap());
            }
        }
        all
    }
    fn leftovers(data: &Path) -> Vec<&'static str> {
        [IMPORT_PART, IMPORT_OLD, IMPORT_JOURNAL].into_iter().filter(|n| data.join(n).exists()).collect()
    }

    /// The disk's steps, failing the `fail_at`-th one; `dead`: every later one too, as when the app is killed there.
    struct Faulty {
        calls: usize,
        fail_at: usize,
        dead: bool,
        disk: Disk,
    }
    impl Faulty {
        fn step(&mut self) -> std::io::Result<()> {
            let n = self.calls;
            self.calls += 1;
            if n == self.fail_at || (self.dead && n > self.fail_at) {
                return Err(std::io::Error::other(format!("fault at step {n}")));
            }
            Ok(())
        }
    }
    impl Steps for Faulty {
        fn rename(&mut self, from: &Path, to: &Path) -> std::io::Result<()> {
            self.step()?;
            self.disk.rename(from, to)
        }
        fn remove(&mut self, path: &Path) -> std::io::Result<()> {
            self.step()?;
            self.disk.remove(path)
        }
        fn make_dirs(&mut self, path: &Path) -> std::io::Result<()> {
            self.step()?;
            self.disk.make_dirs(path)
        }
        fn write(&mut self, path: &Path, bytes: &[u8]) -> std::io::Result<()> {
            self.step()?;
            self.disk.write(path, bytes)
        }
        fn sync(&mut self, dir: &Path) -> std::io::Result<()> {
            self.step()?;
            self.disk.sync(dir)
        }
    }

    /// This phone (Zelda and Mario played) and a backup of another one where both went on and Tetris was played too:
    /// "use the backup's saves" for all three.
    fn replacing() -> (tempfile::TempDir, ImportPlan, BTreeMap<String, Vec<u8>>, BTreeMap<String, Vec<u8>>) {
        let (other, games) = played();
        write(other.path(), &format!("saves/{ZELDA}/Zelda.srm"), b"more hearts", 5_000);
        write(other.path(), &format!("states/{MARIO}/Mario.pstate.auto.z"), b"world 8", 5_000);
        write(other.path(), &format!("saves/{TETRIS}/Tetris.srm"), b"high score", 5_000);
        let (manifest, zip) = zipped(other.path(), &games);
        let (phone, _) = played();
        let plan = read_backup(phone.path(), Some(&manifest), &names(&zip), &games).unwrap().plan(true);
        let fresh = tempfile::tempdir().unwrap();
        apply(&plan, &zip, fresh.path());
        let wanted = snapshot(fresh.path());
        (phone, plan, zip, wanted)
    }

    #[test]
    fn an_import_that_fails_at_any_step_leaves_the_phones_saves_or_puts_all_of_the_backups_in() {
        let (_, plan, zip, wanted) = replacing();
        assert_eq!(plan.restored, 3);
        // How many steps a whole import takes.
        let (phone, _) = played();
        unpack(&plan, &zip, phone.path());
        let mut count = Faulty { calls: 0, fail_at: usize::MAX, dead: false, disk: Disk { root: PathBuf::new() } };
        commit_with(phone.path(), &plan, &mut count).unwrap();
        assert_eq!(snapshot(phone.path()), wanted);
        assert!(count.calls > 8, "every folder moves: {} steps", count.calls);
        for fail_at in 0..count.calls {
            for dead in [false, true] {
                let (phone, _) = played();
                let before = snapshot(phone.path());
                assert_ne!(before, wanted);
                unpack(&plan, &zip, phone.path());
                let result = commit_with(phone.path(), &plan, &mut Faulty { calls: 0, fail_at, dead, disk: Disk { root: PathBuf::new() } });
                let committed = phone.path().join(IMPORT_JOURNAL).exists();
                let case = format!("step {fail_at} {}", if dead { "killed" } else { "failed" });
                if !dead {
                    // The app lives on: the player is told what happened, and it is true.
                    match &result {
                        Ok(()) => assert_eq!(snapshot(phone.path()), wanted, "{case}: imported"),
                        Err(_) => assert_eq!(snapshot(phone.path()), before, "{case}: your saves are as they were"),
                    }
                }
                // The next start, before any game: one whole set per phone, never a game without its saves.
                recover_import(phone.path()).unwrap();
                let after = snapshot(phone.path());
                if dead {
                    assert_eq!(after, if committed || result.is_ok() { wanted.clone() } else { before.clone() }, "{case}");
                } else {
                    assert_eq!(after, if result.is_ok() { wanted.clone() } else { before.clone() }, "{case}: after the next start");
                }
                assert!(leftovers(phone.path()).is_empty(), "{case}: {:?} left", leftovers(phone.path()));
            }
        }
    }

    #[test]
    fn an_import_killed_while_unpacking_changes_nothing_and_its_files_go_at_the_next_start() {
        let (_, plan, zip, _) = replacing();
        let (phone, _) = played();
        let before = snapshot(phone.path());
        // Half of the files unpacked, then the app was gone.
        let half = ImportPlan { take: plan.take[..plan.take.len() / 2].to_vec(), ..Default::default() };
        unpack(&half, &zip, phone.path());
        recover_import(phone.path()).unwrap();
        assert_eq!(snapshot(phone.path()), before);
        assert!(leftovers(phone.path()).is_empty());
        // A commit never starts on a part that lacks a folder the plan places.
        unpack(&half, &zip, phone.path());
        assert!(commit_import(phone.path(), &plan).is_err());
        assert_eq!(snapshot(phone.path()), before);
    }

    #[test]
    fn a_game_started_before_an_interrupted_import_was_finished_keeps_what_it_saved() {
        let (_, plan, zip, wanted) = replacing();
        // Killed right after Zelda's battery save moved aside, before the backup's moved in.
        let zelda = format!("saves/{ZELDA}");
        for fail_at in 0.. {
            let (p, _) = played();
            unpack(&plan, &zip, p.path());
            let _ = commit_with(p.path(), &plan, &mut Faulty { calls: 0, fail_at, dead: true, disk: Disk { root: PathBuf::new() } });
            if p.path().join(IMPORT_OLD).join(&zelda).exists() && !p.path().join(&zelda).exists() {
                // A game makes its folder and saves there before the next start ran.
                write(p.path(), &format!("{zelda}/Zelda.srm"), b"played since", 9_000);
                recover_import(p.path()).unwrap();
                let after = snapshot(p.path());
                assert_eq!(after[&format!("{zelda}/Zelda.srm")], b"played since");
                let mut expected = wanted.clone();
                expected.insert(format!("{zelda}/Zelda.srm"), b"played since".to_vec());
                assert_eq!(after, expected);
                assert!(leftovers(p.path()).is_empty());
                // The phone's own earlier battery save is not thrown away either.
                let kept: Vec<_> = std::fs::read_dir(p.path().join(IMPORT_KEPT)).unwrap().flatten().collect();
                assert_eq!(kept.len(), 1);
                assert_eq!(std::fs::read(kept[0].path().join(&zelda).join("Zelda.srm")).unwrap(), b"hearts");
                return;
            }
            assert!(fail_at < 100, "no step moves Zelda aside");
        }
    }


    #[test]
    fn a_recovery_killed_at_any_step_after_a_game_saved_meanwhile_loses_neither_save() {
        let (_, plan, zip, wanted) = replacing();
        let zelda = format!("saves/{ZELDA}");
        let mut expected = wanted.clone();
        expected.insert(format!("{zelda}/Zelda.srm"), b"played since".to_vec());
        for fail_at in 0.. {
            let p = killed_with_zelda_aside(&plan, &zip);
            write(p.path(), &format!("{zelda}/Zelda.srm"), b"played since", 9_000);
            // This start's recovery is killed too, at step `fail_at`; the one after it runs through.
            let mut steps = Faulty { calls: 0, fail_at, dead: true, disk: Disk { root: p.path().to_path_buf() } };
            let done = recover_with(p.path(), &mut steps).is_ok();
            recover_import(p.path()).unwrap();
            assert_eq!(snapshot(p.path()), expected, "killed at recovery step {fail_at}");
            let kept: Vec<_> = std::fs::read_dir(p.path().join(IMPORT_KEPT)).unwrap().flatten().collect();
            assert_eq!(std::fs::read(kept[0].path().join(&zelda).join("Zelda.srm")).unwrap(), b"hearts", "step {fail_at}");
            assert!(leftovers(p.path()).is_empty());
            if done {
                break;
            }
            assert!(fail_at < 100);
        }
    }

    /// Killed right after Zelda's battery save moved aside, before the backup's moved in: the phone in that state.
    fn killed_with_zelda_aside(plan: &ImportPlan, zip: &BTreeMap<String, Vec<u8>>) -> tempfile::TempDir {
        let zelda = format!("saves/{ZELDA}");
        for fail_at in 0..100 {
            let (p, _) = played();
            unpack(plan, zip, p.path());
            let _ = commit_with(p.path(), plan, &mut Faulty { calls: 0, fail_at, dead: true, disk: Disk { root: PathBuf::new() } });
            if p.path().join(IMPORT_OLD).join(&zelda).exists() && !p.path().join(&zelda).exists() {
                return p;
            }
        }
        panic!("no step moves Zelda aside");
    }

    #[test]
    fn an_empty_folder_a_start_made_before_an_interrupted_import_was_finished_does_not_cost_the_saves() {
        let (_, plan, zip, wanted) = replacing();
        let p = killed_with_zelda_aside(&plan, &zip);
        // The recovery failed once and a game started: its folder is made, nothing saved yet.
        std::fs::create_dir_all(p.path().join(format!("saves/{ZELDA}"))).unwrap();
        recover_import(p.path()).unwrap();
        assert_eq!(snapshot(p.path()), wanted);
        assert!(leftovers(p.path()).is_empty());
    }

    #[test]
    fn an_interrupted_import_whose_unpacked_files_went_missing_gives_the_phones_saves_back() {
        let (_, plan, zip, _) = replacing();
        let (phone, _) = played();
        let before = snapshot(phone.path());
        let p = killed_with_zelda_aside(&plan, &zip);
        // Whatever took the part away (an older build removed it at the next import): nothing is left without saves.
        std::fs::remove_dir_all(p.path().join(IMPORT_PART)).unwrap();
        recover_import(p.path()).unwrap();
        let after = snapshot(p.path());
        for (name, bytes) in &before {
            let folder = name.rsplit_once('/').unwrap().0;
            assert!(after.keys().any(|n| n.starts_with(&format!("{folder}/"))), "{folder} has no saves: {after:?}");
            if name.starts_with(&format!("saves/{ZELDA}/")) {
                assert_eq!(&after[name], bytes, "Zelda's own battery save is back");
            }
        }
        assert!(leftovers(p.path()).is_empty());
    }

}
