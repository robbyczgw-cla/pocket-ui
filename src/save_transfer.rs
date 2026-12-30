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

use crate::save_import::{ChoiceSeen, ImportPending};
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
/// The games' saves here couldn't be read, or putting the backup's in place failed: everything is as it was.
pub const NOT_IMPORTED: &str = "Import couldn't finish. Your saves are unchanged.";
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

/// What belongs to a PSP's memory stick but is no save (`parts` is where `name` lies, below the game's folder or below
/// `saves/`): `PSP/NAND` (fonts PPSSPP installed from a disc), `PSP/PLUGINS` and `PSP/TEXTURES` (mirrored from outside), and
/// the mirror's own notes and conflict copies. They stay on their device: no backup, mirror or copy takes or brings them.
///
/// Only right below a `PSP` folder at the stick's root. A 3DS has a `nand` folder of its own, with saves in it.
pub(crate) fn is_psp_system<P: AsRef<str>>(parts: &[P], name: &str) -> bool {
    let psp = |p: &P| p.as_ref().eq_ignore_ascii_case("PSP");
    name.starts_with(".psp-memstick-")
        || ((matches!(parts, [p] if psp(p)) || matches!(parts, [k, p] if is_key(k.as_ref()) && psp(p)))
            && ["NAND", "PLUGINS", "TEXTURES"].iter().any(|n| name.eq_ignore_ascii_case(n)))
}

/// Whether a path below a game's folder (`PSP/NAND/font.pgf`) is one of [`is_psp_system`] or lies in one.
pub(crate) fn in_psp_system(below: &str) -> bool {
    let parts: Vec<&str> = below.split('/').collect();
    (0..parts.len()).any(|n| is_psp_system(&parts[..n], parts[n]))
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
        // Before anything is entered: what is private to a game's moments leaves this device in no way.
        if is_psp_system(parts, &name) || crate::moments::outside::stays_here(&entry.file_name()) {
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

/// Whether a backup takes a file of this name (`saves/<key>/…`): whether a game "has saves" goes by it.
pub(crate) fn is_save(name: &Path) -> bool {
    let mut parts: Vec<String> = Vec::new();
    for part in name.components().skip(2) {
        let Some(text) = part.as_os_str().to_str() else { return false };
        if is_psp_system(&parts, text) || crate::moments::outside::stays_here(part.as_os_str()) {
            return false;
        }
        parts.push(text.to_string());
    }
    parts.last().is_some_and(|n| !is_scrap(n))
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

/// `saves/<key>/a/b.srm` as (folder, key, rest), when every part is a plain name. What is private to the moments of the phone
/// the backup is from means nothing here, and a mark of its own would say something untrue. A PSP's system files, which older
/// backups hold, are left in the zip.
fn entry_parts(name: &str) -> Option<(&'static str, &str, &str)> {
    if name.len() > 512 || name.contains(['\\', '\0']) {
        return None;
    }
    let mut parts = name.splitn(3, '/');
    let first = parts.next()?;
    let folder = FOLDERS.into_iter().find(|f| *f == first)?;
    let key = parts.next().filter(|k| is_key(k))?;
    let rest = parts.next()?;
    let plain = |part: &str| !part.is_empty() && part != "." && part != ".." && !is_scrap(part) && !crate::moments::outside::stays_here(part.as_ref());
    (rest.split('/').count() <= MAX_DEPTH && rest.split('/').all(plain) && !in_psp_system(rest)).then_some((folder, key, rest))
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
    /// These games' files here as they were when the player was asked.
    seen: ChoiceSeen,
    /// Console and file name of the games that are in the library here.
    known: BTreeMap<String, (String, String)>,
}

/// What to do with a backup: `PocketBase.importApply` does exactly this.
#[derive(Debug, Default, PartialEq)]
pub struct ImportPlan {
    pub take: Vec<Take>,
    /// Folders under the app's data that go before the backup's files move in (a game's whole set here).
    pub remove: Vec<String>,
    /// Folders that move in, each as a whole.
    pub place: Vec<String>,
    /// Games that get the backup's saves, and games that keep the phone's.
    pub restored: usize,
    pub kept: usize,
    /// What the player decided on, for the games the import touches. It must still be so when it begins.
    pub(crate) seen: ChoiceSeen,
    /// Console and file name of those games, where the library has them.
    pub(crate) games: BTreeMap<String, (String, String)>,
}

impl ImportPlan {
    /// A plan that only counts games, for what is said about one.
    pub fn counted(restored: usize, kept: usize) -> ImportPlan {
        ImportPlan { restored, kept, ..Default::default() }
    }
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
    let mut backup = Backup::default();
    for (key, files) in by_key {
        let to = &target[&key];
        // Read whole, and strictly: what can't be read is never "no saves here".
        match backup.seen.look(data, to) {
            Ok(true) => _ = backup.here.insert(to.clone()),
            Ok(false) => {}
            Err(e) => {
                eprintln!("saves import: {to} not read: {e}");
                return Err(match ImportPending::of(&e) {
                    Some(pending) => pending.words(),
                    None if e.raw_os_error() == Some(libc::EBUSY) => crate::save_copy::SAVES_IN_USE,
                    None => NOT_IMPORTED,
                });
            }
        }
        if let Some(k) = known.iter().find(|k| &k.key == to) {
            backup.known.insert(to.clone(), (k.system.clone(), k.file.clone()));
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
    /// `replace`: the backup's saves also for the games that have saves here. The answer counts for what the player was
    /// asked about, so it can be given once.
    pub fn plan(self, replace: bool) -> ImportPlan {
        let mut plan = ImportPlan::default();
        let mut touched = BTreeSet::new();
        for (key, takes) in &self.games {
            let here = self.here.contains(key);
            if here && !replace {
                plan.kept += 1;
                continue;
            }
            plan.restored += 1;
            touched.insert(key.as_str());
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
        plan.games = self.known.into_iter().filter(|(k, _)| touched.contains(k.as_str())).collect();
        plan.seen = self.seen.only(&touched);
        plan
    }
}

/// `saves/<16 hex>` or `states/<16 hex>`, and nothing else.
pub(crate) fn is_game_folder(name: &str) -> bool {
    name.split_once('/').is_some_and(|(folder, key)| FOLDERS.contains(&folder) && is_key(key))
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
pub(crate) mod tests {
    use super::*;
    use crate::save_import::{commit_import, Imported, IMPORT_PART};

    const ZELDA: &str = "00000000000000aa";
    const MARIO: &str = "00000000000000bb";
    const TETRIS: &str = "00000000000000cc";

    pub(crate) fn write(data: &Path, name: &str, bytes: &[u8], written_s: u64) {
        let path = data.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, bytes).unwrap();
        let file = std::fs::File::options().write(true).open(&path).unwrap();
        file.set_modified(UNIX_EPOCH + std::time::Duration::from_secs(written_s)).unwrap();
    }
    /// A Continue as the player writes it.
    pub(crate) fn moment(name: &str) -> Vec<u8> {
        crate::state_file::pack(format!("{name:.<300}").as_bytes()).unwrap()
    }
    pub(crate) fn known(key: &str, system: &str, file: &str) -> Known {
        Known { key: key.into(), system: system.into(), file: file.into(), title: file.into(), core: String::new() }
    }
    /// A phone on which Zelda (in-game save, moment, slot with its picture) and Mario (a moment) were played.
    fn played() -> (tempfile::TempDir, Vec<Known>) {
        let d = tempfile::tempdir().unwrap();
        write(d.path(), &format!("saves/{ZELDA}/Zelda.srm"), b"hearts", 1_000);
        write(d.path(), &format!("states/{ZELDA}/Zelda.pstate.auto.z"), &moment("Zelda"), 2_000);
        write(d.path(), &format!("states/{ZELDA}/Zelda.pstate1"), b"slot one", 1_500);
        write(d.path(), &format!("states/{ZELDA}/Zelda.pstate1.png"), b"picture", 1_500);
        write(d.path(), &format!("states/{MARIO}/Mario.pstate.auto.z"), &moment("world 4"), 3_000);
        // What a start leaves for a game that was never saved, and what a kill leaves mid-write.
        std::fs::create_dir_all(d.path().join(format!("saves/{TETRIS}"))).unwrap();
        write(d.path(), &format!("states/{MARIO}/Mario.pstate2.tmp"), b"half", 3_000);
        (d, vec![known(ZELDA, "gba", "Zelda.gba"), known(MARIO, "snes", "Mario.sfc"), known(TETRIS, "gb", "Tetris.gb")])
    }
    /// What Android does with a plan, on plain files: `SaveBackup.apply` unpacks into the part, [`commit_import`] swaps.
    fn apply(plan: ImportPlan, zip: &BTreeMap<String, Vec<u8>>, to: &Path) {
        unpack(&plan, zip, to);
        let ended = commit_import(to, plan);
        assert!(matches!(ended, Imported::Done(_)), "{ended:?}");
    }
    pub(crate) fn unpack(plan: &ImportPlan, zip: &BTreeMap<String, Vec<u8>>, to: &Path) {
        let part = to.join(IMPORT_PART);
        for take in &plan.take {
            let path = part.join(&take.to);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, &zip[&take.entry]).unwrap();
            std::fs::File::options().write(true).open(&path).unwrap().set_modified(UNIX_EPOCH + std::time::Duration::from_millis(take.written_ms)).unwrap();
        }
    }
    /// The zip an export of `data` makes: every planned file by its name, and the manifest.
    pub(crate) fn zipped(data: &Path, games: &[Known]) -> (String, BTreeMap<String, Vec<u8>>) {
        let plan = export_plan(data, games, 1_762_000_000);
        (plan.manifest.clone(), plan.files.iter().map(|(name, path)| (name.clone(), std::fs::read(path).unwrap())).collect())
    }
    pub(crate) fn names(zip: &BTreeMap<String, Vec<u8>>) -> Vec<String> {
        zip.keys().cloned().collect()
    }
    pub(crate) fn read(data: &Path, name: &str) -> Option<Vec<u8>> {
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
        assert_eq!(plan.sentence(), "2 games have their saves back.");
        apply(plan, &zip, fresh.path());
        for (name, bytes) in [
            (format!("saves/{ZELDA}/Zelda.srm"), &b"hearts"[..]),
            (format!("states/{ZELDA}/Zelda.pstate.auto.z"), &moment("Zelda")),
            (format!("states/{ZELDA}/Zelda.pstate1"), b"slot one"),
            (format!("states/{ZELDA}/Zelda.pstate1.png"), b"picture"),
            (format!("states/{MARIO}/Mario.pstate.auto.z"), &moment("world 4")),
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
        apply(whole.plan(true), &zip, phone.path());
        let mut after = snapshot(phone.path());
        for (key, game, name) in [(ZELDA, "Zelda", "Zelda"), (MARIO, "Mario", "world 4")] {
            assert_eq!(after.remove(&format!("states/{key}/{game}.pstate.auto.z.kept0")), Some(moment(name)), "the Continue that made way is kept");
        }
        assert_eq!(after, before, "besides that the phone's own backup put back changes nothing");
    }

    #[test]
    fn a_moment_stays_newer_than_the_in_game_save_it_was_made_after() {
        // `frozen` doesn't go back to a moment that is older than the in-game save: their order has to come back too.
        let (phone, games) = played();
        let (manifest, zip) = zipped(phone.path(), &games);
        let fresh = tempfile::tempdir().unwrap();
        apply(read_backup(fresh.path(), Some(&manifest), &names(&zip), &games).unwrap().plan(false), &zip, fresh.path());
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
        apply(keep, &zip, later.path());
        assert_eq!(read(later.path(), &format!("saves/{ZELDA}/Zelda.srm")).as_deref(), Some(&b"new hearts"[..]), "what was played since is not overwritten");
        assert_eq!(read(later.path(), &format!("states/{MARIO}/Mario.pstate.auto.z")), Some(moment("world 4")));
        assert!(read(later.path(), &format!("states/{ZELDA}/Zelda.pstate1")).is_none(), "no file of the backup is mixed into a game that keeps its own");
        // The other answer: the backup's, whole. Nothing of the phone's set stays beside it.
        let backup = read_backup(later.path(), Some(&manifest), &names(&zip), &games).unwrap();
        let replace = backup.plan(true);
        assert_eq!((replace.restored, replace.kept), (2, 0));
        apply(replace, &zip, later.path());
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
        apply(backup.plan(false), &zip, other.path());
        assert_eq!(read(other.path(), "saves/11111111111111aa/Zelda.srm").as_deref(), Some(&b"hearts"[..]), "Zelda's saves are under the key it has here");
        assert_eq!(read(other.path(), "states/11111111111111aa/Zelda.pstate1").as_deref(), Some(&b"slot one"[..]));
        assert!(!other.path().join("saves/11111111111111dd").exists(), "a file of the same name on another console is another game");
        assert_eq!(read(other.path(), &format!("states/{MARIO}/Mario.pstate.auto.z")), Some(moment("world 4")), "a game that isn't here yet waits under its own key");
        // Two games here with that name on that console: nobody can say which, so it waits too.
        let twins = tempfile::tempdir().unwrap();
        let two = vec![known("11111111111111aa", "gba", "Zelda.gba"), known("22222222222222aa", "gba", "Zelda.gba")];
        apply(read_backup(twins.path(), Some(&manifest), &names(&zip), &two).unwrap().plan(false), &zip, twins.path());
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
        apply(read_backup(other.path(), Some(&manifest), &names(&zip), &there).unwrap().plan(false), &zip, other.path());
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
    pub(crate) fn snapshot(data: &Path) -> BTreeMap<String, Vec<u8>> {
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

    /// The mark, a game's private files and everything in their folder stay on this phone. The plan is the one that
    /// `scripts/android/test/SavesTransferTest.java` hands to `SaveBackup.java`, which makes the finished ZIP of it. A
    /// backup from somewhere else that has such names brings none of them.
    #[test]
    fn private_names_never_leave() {
        let (phone, games) = played();
        let private = ["Zelda.pstate.auto.z.held", ".pui-0123456789abcdef-1.new", ".pui-empty/notes.txt", ".pui-empty/a/b.srm"].map(|n| format!("states/{ZELDA}/{n}"));
        for name in &private {
            write(phone.path(), name, b"private", 2_500);
        }
        let plan = export_plan(phone.path(), &games, 1_762_000_000);
        let whole = |json: &str| {
            let mut plan: serde_json::Value = serde_json::from_str(json).unwrap();
            plan["manifest"] = serde_json::from_str(plan["manifest"].as_str().unwrap()).unwrap();
            plan
        };
        let planned = plan.json().replace(phone.path().to_str().unwrap(), "{files}");
        assert_eq!(whole(&planned), whole(include_str!("../tests/fixtures/saves-export-plan.json")));

        let (_, mut zip) = zipped(phone.path(), &games);
        for name in &private {
            zip.insert(name.clone(), b"another phone's".to_vec());
        }
        let mut manifest: serde_json::Value = serde_json::from_str(&plan.manifest).unwrap();
        for name in &private {
            manifest["files"][name] = 2_500_000.into();
        }
        let fresh = tempfile::tempdir().unwrap();
        let import = read_backup(fresh.path(), Some(&manifest.to_string()), &names(&zip), &games).unwrap().plan(true);
        apply(import, &zip, fresh.path());
        assert_eq!(read(fresh.path(), &format!("states/{ZELDA}/Zelda.pstate.auto.z")), Some(moment("Zelda")));
        for name in &private {
            assert_eq!(read(fresh.path(), name), None, "{name}");
        }
    }

    /// Fonts that PPSSPP put into the stick's NAND are no saves: they don't fill a backup, don't count as one, and don't come
    /// out of an older one. The same names elsewhere are somebody's saves.
    #[test]
    fn a_psps_system_files_stay_on_their_device() {
        const PSP: &str = "00000000000000cc";
        let phone = tempfile::tempdir().unwrap();
        let data = phone.path();
        write(data, &format!("saves/{PSP}/PSP/NAND/data/ltn0.pgf"), b"font", 1);
        assert_eq!(games_with_saves(data), 0, "fonts alone are no save");
        for n in 0..=MAX_FILES {
            std::fs::write(data.join(format!("saves/{PSP}/PSP/NAND/{n}")), b"").unwrap();
        }
        write(data, &format!("saves/{PSP}/PSP/SAVEDATA/ULUS10041/DATA.BIN"), b"save", 1);
        write(data, &format!("saves/{PSP}/PSP/nand/x"), b"font", 1);
        write(data, "saves/00000000000000dd/nand/data/save.bin", b"3ds", 1);
        write(data, "saves/00000000000000ee/Wii/title/save.bin", b"wii", 1);
        let games = [known(PSP, "psp", "Game.iso")];
        let (_, zip) = zipped(data, &games);
        let taken: Vec<&str> = zip.keys().map(String::as_str).collect();
        assert_eq!(taken, [format!("saves/{PSP}/PSP/SAVEDATA/ULUS10041/DATA.BIN").as_str(), "saves/00000000000000dd/nand/data/save.bin", "saves/00000000000000ee/Wii/title/save.bin"]);
        // A backup of an older version.
        let entries = [format!("saves/{PSP}/PSP/NAND/data/ltn0.pgf"), format!("saves/{PSP}/PSP/SAVEDATA/ULUS10041/DATA.BIN")];
        let list: BTreeMap<&str, u64> = entries.iter().map(|n| (n.as_str(), 1)).collect();
        let manifest = serde_json::json!({ "format": 1, "app": "pocket-ui", "files": list }).to_string();
        let empty = tempfile::tempdir().unwrap();
        let plan = read_backup(empty.path(), Some(&manifest), &entries, &games).unwrap().plan(false);
        assert_eq!(plan.take.iter().map(|t| t.entry.as_str()).collect::<Vec<_>>(), [entries[1].as_str()]);
    }
}
