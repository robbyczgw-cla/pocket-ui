//! Games folders picked with Android's folder picker (Settings › Games › Add games › Pick a folder…, the first start's "Your games"
//! and the "Read your games" sheet), kept across restarts like the first start's folders (`android_first_start::kept_folders`).
//! The list of picked folders is Android's (`PocketBase.roots`, the grants it keeps for the app); this module decides how
//! the view reads each one and keeps what it needs for that in `picked.json` in the view's data folder.
//!
//! - **By path:** a folder of internal storage or a card that the view can read where it is (All files access) and that holds
//!   one folder per system (a ROMs folder) is read there, as any ROMs folder is: its games are the files themselves.
//! - **Through Android:** otherwise (no such access, a single system's folder picked, games loose in a folder) Android lets
//!   the view read the folder document by document. Its games then stand under `<data>/picked/<folder>/<system>/…` as small
//!   placeholder files, each in its system's folder as the Mobile view sorted it (`document_library::system`: the nearest
//!   folder named for a system, else the picked folder's name, else the file type), the disc sheets and `gamelist.xml` with
//!   their text, a known BIOS file as big as Android lists it but taking no room. The shelf, the search and every list read them as any
//!   folder; a game started from there goes to the player as its document (`document`), as the Mobile view started it. A
//!   folder read through Android stays so while the view can't read it by path, so its games keep their place.
//!
//! Either way a game's key in the player is that of its document (`authority:id`, `android_handheld::game_key`): the
//! Mobile view's, so saves and moments made there are the same game's here.
use std::collections::{BTreeMap, HashMap};
use std::path::{Component, Path, PathBuf};

use serde::{Deserialize, Serialize};

/// The placeholders' folder, under the view's data folder.
pub const DIR: &str = "picked";
/// A BIOS placeholder is never longer (every known BIOS is far smaller, so it still has a wrong size): a file system may
/// refuse the length of a huge file of that name.
const MAX_BIOS_PLACEHOLDER: u64 = 64 << 20;
/// What the view keeps about the picked folders, in its data folder.
pub const INDEX: &str = "picked.json";

/// One picked folder.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Folder {
    /// Android's tree URI, as the picker gave it.
    pub tree: String,
    /// Its document id ("primary:ROMs", "1234-ABCD:Games").
    pub id: String,
    /// Read through Android (placeholders), not by path.
    #[serde(default)]
    pub documents: bool,
    /// Through Android: each placeholder by its path under the folder's placeholder folder, with its document.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub files: BTreeMap<String, Doc>,
    /// Through Android: a disc sheet's files (`document_library::Part`: URI, name beside the sheet), by the sheet's placeholder.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub parts: BTreeMap<String, Vec<(String, String)>>,
    /// Through Android: battery save documents (`.srm`, `.sav`, `.rtc`, `.dsv`, `.mcr`) seen in the same SAF listing.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub saves: Vec<SaveDoc>,
}

/// A battery save document discovered inside a folder read through Android (SAF).
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct SaveDoc {
    pub relative: String,
    #[serde(default = "unknown_size")]
    pub size: i64,
}

/// A document of a folder read through Android.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Doc {
    pub uri: String,
    /// The document id ("primary:ROMs/gba/x.gba"): the game's key in the player.
    #[serde(default)]
    pub id: String,
    /// Its path under the picked folder, as Android lists it (another emulator app is handed this with the URI).
    #[serde(default)]
    pub relative: String,
    /// Its bytes as Android lists them; -1 when Android didn't say.
    #[serde(default = "unknown_size")]
    pub size: i64,
}

fn unknown_size() -> i64 {
    -1
}

#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Index {
    #[serde(default)]
    pub folders: Vec<Folder>,
}

impl Index {
    pub fn load(data: &Path) -> Self {
        crate::fsutil::read_json_or_backup(&data.join(INDEX)).unwrap_or_default()
    }
    pub fn save(&self, data: &Path) -> std::io::Result<()> {
        crate::fsutil::write_json(&data.join(INDEX), self)?;
        forget_cache();
        Ok(())
    }
    pub fn folder(&self, tree: &str) -> Option<&Folder> {
        self.folders.iter().find(|f| f.tree == tree)
    }
}

/// How many folders were picked with Android's folder picker, and how many of them are read through Android.
pub fn count(data: &Path) -> (usize, usize) {
    let index = Index::load(data);
    (index.folders.len(), index.folders.iter().filter(|f| f.documents).count())
}

/// How the view reads a picked folder.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Mode {
    /// Where it is (its real path).
    Path(PathBuf),
    /// Through Android: its placeholders' folder.
    Documents(PathBuf),
}

/// Why a picked folder can't be read at all.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Refused {
    /// Not a folder of the device's storage or a card (a cloud app, another app's own storage).
    OtherApp,
    /// Not a tree URI this module understands.
    Unreadable,
}

/// The document authority and id of a tree URI (`content://<authority>/tree/<id>`, the id percent-encoded).
pub fn tree_id(tree: &str) -> Option<(String, String)> {
    let rest = tree.strip_prefix("content://")?;
    let (authority, rest) = rest.split_once('/')?;
    let rest = rest.strip_prefix("tree/")?;
    let id = decode(rest.split('/').next()?)?;
    (!authority.is_empty() && !id.is_empty()).then(|| (authority.to_string(), id))
}

/// Percent-decoding of one URI segment (UTF-8). None for a broken escape.
fn decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let hex = std::str::from_utf8(b.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The volume and the path inside it of a storage document id ("primary:ROMs/gba" → ("primary", "ROMs/gba")). The top of
/// a volume has an empty path. None for an id that isn't one (no volume, a `..`).
fn split_id(id: &str) -> Option<(&str, &str)> {
    let (volume, inner) = id.split_once(':')?;
    let inner = inner.trim_end_matches('/');
    let safe = !volume.is_empty() && !volume.contains('/') && volume != "." && volume != ".." && Path::new(inner).components().all(|c| matches!(c, Component::Normal(_)));
    safe.then_some((volume, inner))
}

/// Where a storage document is on the device ("primary:ROMs" → /storage/emulated/0/ROMs, "1234-ABCD:" → /storage/1234-ABCD).
pub fn real_path(id: &str) -> Option<PathBuf> {
    let (volume, inner) = split_id(id)?;
    let top = match volume {
        "primary" => PathBuf::from("/storage/emulated/0"),
        // A card Android mounts outside /storage is where Android says it is.
        card => crate::android_volumes::root_named(card).unwrap_or_else(|| Path::new("/storage").join(card)),
    };
    Some(if inner.is_empty() { top } else { top.join(inner) })
}

/// A picked folder's placeholder folder: `<data>/picked/<its name>-<8 hex>` (the hex tells two folders of one name apart).
pub fn mirror_root(data: &Path, id: &str) -> PathBuf {
    let name: String = id.rsplit(['/', ':']).find(|s| !s.is_empty()).unwrap_or("folder").chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).take(40).collect();
    let hash = id.bytes().fold(0x811c9dc5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x01000193));
    data.join(DIR).join(format!("{name}-{hash:08x}"))
}

/// `id` is the document `folder` or inside it (both document ids of one volume).
fn inside(folder: &str, id: &str) -> bool {
    let (Some((fv, fi)), Some((v, i))) = (split_id(folder), split_id(id)) else { return false };
    fv == v && (fi.is_empty() || i == fi || i.strip_prefix(fi).is_some_and(|r| r.starts_with('/')))
}

/// Whether the view can read `dir` by path as the ROMs folder it is, every game in it on the shelf: listable,
/// at least one folder named for a system, each such folder with the system's own folder name ("gba", not "Game Boy
/// Advance") and its games at most one folder deep (as the shelf reads a system's folder), and no game anywhere else (loose
/// beside them, in a folder of another name). Otherwise, or past a few thousand entries, the folder is read through
/// Android, which sorts every game as the Mobile view did (`placement`).
pub fn games_root(dir: &Path) -> bool {
    // A picked `bios` folder is no games folder: the BIOS is looked for in a games folder's `bios`, which its placeholders have.
    if dir.to_string_lossy().contains(['&', '<', '>', '"']) || dir.file_name().is_some_and(|n| is_bios(&n.to_string_lossy())) {
        return false;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return false };
    let mut budget = 5000usize;
    let mut systems = 0;
    let mut seen = std::collections::HashSet::new();
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        let is_dir = e.file_type().is_ok_and(|t| t.is_dir());
        if !is_dir {
            if is_game(&name) {
                return false;
            }
            continue;
        }
        let deepest_ok = match crate::document_library::system(&name) {
            // A system's folder twice ("gba" and "GBA"): the system list reads one of them.
            Some(s) if s.0.eq_ignore_ascii_case(&name) && !seen.insert(s.0) => return false,
            Some(s) if s.0.eq_ignore_ascii_case(&name) => {
                systems += 1;
                1
            }
            Some(_) => return false,
            None if name.starts_with('.') || name.eq_ignore_ascii_case("bios") => continue,
            // Another folder: no game may be in it at all.
            None => -1,
        };
        if !games_within(&e.path(), 0, deepest_ok, &mut budget) {
            return false;
        }
    }
    systems > 0
}

/// A file the shelf would list for some system (its type).
fn is_game(name: &str) -> bool {
    crate::document_library::shelf_type(&crate::document_library::game_type(name))
}

/// No game deeper than `deepest_ok` folders below `dir` (-1: none at all); false too when the walk runs out of `budget`.
fn games_within(dir: &Path, depth: i32, deepest_ok: i32, budget: &mut usize) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else { return true };
    for e in entries.flatten() {
        if *budget == 0 {
            return false;
        }
        *budget -= 1;
        let name = e.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        if e.file_type().is_ok_and(|t| t.is_dir()) {
            // The shelf skips a folder named "_…" (`library::scan`): a game in it would be missed.
            let deepest = if name.starts_with('_') { -1 } else { deepest_ok };
            if !games_within(&e.path(), depth + 1, deepest, budget) {
                return false;
            }
        } else if depth > deepest_ok && is_game(&name) {
            return false;
        }
    }
    true
}

// ---- placeholders' documents (the player's keys, the start) --------------------------------------------------------

/// The view's data folder, once the app set it (`set_data`): `game_key` and the start know placeholders by it.
static DATA: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();
/// Each placeholder's document id and size, from `picked.json` as last read (read again when it was saved).
static IDS: std::sync::RwLock<Option<HashMap<PathBuf, (String, i64)>>> = std::sync::RwLock::new(None);

pub fn set_data(data: &Path) {
    let _ = DATA.set(data.to_path_buf());
}

/// Counts the saves of `picked.json`: a lookup that read the index before a save never keeps what it read.
static SAVES: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

fn forget_cache() {
    let mut ids = IDS.write().unwrap_or_else(|e| e.into_inner());
    SAVES.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
    *ids = None;
}

/// Every placeholder's path, its document id and size.
fn ids_of(data: &Path, index: &Index) -> HashMap<PathBuf, (String, i64)> {
    index.folders.iter().filter(|f| f.documents).flat_map(|f| {
        let root = mirror_root(data, &f.id);
        f.files.iter().map(move |(at, d)| (root.join(at), (d.id.clone(), d.size)))
    }).collect()
}

/// The document id of a placeholder, with the folder the app set (`set_data`); None without one, or for another path.
pub fn placeholder_id(path: &Path) -> Option<String> {
    placeholder_doc(path).map(|(id, _)| id)
}

/// The game's bytes behind a placeholder, as Android listed them; None when Android didn't say or `path` is none.
pub fn placeholder_size(path: &Path) -> Option<u64> {
    placeholder_doc(path).and_then(|(_, size)| u64::try_from(size).ok())
}

#[cfg(test)]
thread_local! {
    static TEST_DATA: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

#[cfg(test)]
pub struct TestDataGuard {
    prev: Option<PathBuf>,
}

#[cfg(test)]
impl Drop for TestDataGuard {
    fn drop(&mut self) {
        TEST_DATA.with(|cell| *cell.borrow_mut() = self.prev.take());
    }
}

/// Scopes `is_placeholder` and `placeholder_size` to `data` on the current thread for isolated tests.
#[cfg(test)]
pub fn with_test_data(data: &Path) -> TestDataGuard {
    let prev = TEST_DATA.with(|cell| cell.borrow_mut().replace(data.to_path_buf()));
    TestDataGuard { prev }
}

fn placeholder_doc(path: &Path) -> Option<(String, i64)> {
    #[cfg(test)]
    if let Some(data) = TEST_DATA.with(|cell| cell.borrow().clone()) {
        if !path.starts_with(data.join(DIR)) {
            return None;
        }
        return ids_of(&data, &Index::load(&data)).get(path).cloned();
    }
    let data = DATA.get()?;
    if !path.starts_with(data.join(DIR)) {
        return None;
    }
    if let Some(ids) = IDS.read().unwrap_or_else(|e| e.into_inner()).as_ref() {
        return ids.get(path).cloned();
    }
    let saves = SAVES.load(std::sync::atomic::Ordering::SeqCst);
    let ids = ids_of(data, &Index::load(data));
    let id = ids.get(path).cloned();
    let mut cache = IDS.write().unwrap_or_else(|e| e.into_inner());
    if SAVES.load(std::sync::atomic::Ordering::SeqCst) == saves {
        *cache = Some(ids);
    }
    id
}

/// Whether `path` is a placeholder of a folder read through Android (its bytes are not the game's).
pub fn is_placeholder(path: &Path) -> bool {
    #[cfg(test)]
    if let Some(data) = TEST_DATA.with(|cell| cell.borrow().clone()) {
        return path.starts_with(data.join(DIR));
    }
    DATA.get().is_some_and(|d| path.starts_with(d.join(DIR)))
}

/// How a picked folder is read: by path while the view can read it there as a ROMs folder (`readable_root`, `games_root`),
/// else through Android. A folder read through Android stays so while the view can't read it by path as before (a folder
/// that was read by path and no longer can be is read through Android). Only folders of the device's storage and its cards
/// (`android_handheld::STORAGE_AUTHORITY`) can be read at all.
pub fn mode(data: &Path, index: &Index, tree: &str, readable_root: impl Fn(&Path) -> bool) -> Result<Mode, Refused> {
    let (authority, id) = tree_id(tree).ok_or(Refused::Unreadable)?;
    if authority != super::STORAGE_AUTHORITY {
        return Err(Refused::OtherApp);
    }
    let real = real_path(&id).ok_or(Refused::Unreadable)?;
    let mirror = mirror_root(data, &id);
    match index.folder(tree) {
        Some(f) if f.documents => Ok(Mode::Documents(mirror)),
        _ if readable_root(&real) => Ok(Mode::Path(real)),
        _ => Ok(Mode::Documents(mirror)),
    }
}

/// A folder named for the BIOS files, in any case.
fn is_bios(name: &str) -> bool {
    name.eq_ignore_ascii_case("bios")
}

/// Where a document of a picked folder stands among the placeholders: `<system>/<path below the system's folder>` (at most
/// one folder below it, as the shelf reads a system's folder), `bios/<…>` for the BIOS (a folder named `bios`, or the picked
/// folder itself when that is its name). None for a file that is no game
/// of a known system (pictures, films, notes, a gamelist outside a system's folder, a hidden file).
fn placement(relative: &str, root_name: &str) -> Option<String> {
    let parts: Vec<&str> = relative.split('/').collect();
    if parts.iter().any(|p| p.is_empty() || p.starts_with('.') || matches!(*p, "." | "..")) {
        return None;
    }
    let (dirs, file) = parts.split_at(parts.len() - 1);
    let file = file[0];
    let ext = crate::document_library::game_type(file);
    // Before any system: a picked `bios` folder's `dc` is Dreamcast's BIOS folder, not its games.
    let below_bios = dirs.iter().rposition(|d| d.eq_ignore_ascii_case("bios")).map(|b| b + 1).or_else(|| is_bios(root_name).then_some(0));
    if let Some(first) = below_bios {
        return Some(format!("bios/{}", below(&parts[first..])));
    }
    let named = dirs.iter().rposition(|d| crate::document_library::system(d).is_some());
    let (system, rest): (&str, &[&str]) = match named {
        Some(k) => (crate::document_library::system(dirs[k])?.0, &parts[k + 1..]),
        None => match crate::document_library::system(root_name) {
            Some(s) => (s.0, &parts[..]),
            None if file.eq_ignore_ascii_case("gamelist.xml") => return None,
            None => (crate::document_library::system(&ext)?.0, &parts[..]),
        },
    };
    let shown = crate::document_library::shelf_type(&ext) || matches!(ext.as_str(), "img" | "ccd" | "sub" | "ecm" | "pbp" | "elf" | "cht") || file.eq_ignore_ascii_case("gamelist.xml") || crate::hostsys::shelf_extensions(system).contains(&ext.as_str());
    if !shown || rest.is_empty() {
        return None;
    }
    Some(format!("{system}/{}", below(rest)))
}

/// A path below a system's folder as the shelf reads it, one folder deep at most: deeper folders become one folder named
/// after all of them, unambiguous and the same whatever else the folder holds ("A/USA/Game.gba" → "A ∕ USA/Game.gba", a "∕"
/// in a name doubled), so two games never land on one place and a disc sheet stays beside the files of its folder.
fn below(rest: &[&str]) -> String {
    match rest {
        [file] => file.to_string(),
        [dirs @ .., file] => format!("{}/{file}", folder_name(dirs)),
        [] => String::new(),
    }
}

/// The one folder that stands for `dirs` below a system's folder: their names joined (a "∕" in a name doubled); a name the
/// shelf would skip ("_Japan", `library::scan`) starts with a full-width "＿" instead; a name too long for the file system
/// keeps its start and ends in a short hash of the whole, the same every time.
fn folder_name(dirs: &[&str]) -> String {
    let joined = dirs.iter().map(|d| d.replace('\u{2215}', "\u{2215}\u{2215}")).collect::<Vec<_>>().join(" \u{2215} ");
    let joined = match joined.strip_prefix('_') {
        Some(rest) => format!("\u{ff3f}{rest}"),
        None => joined,
    };
    if joined.len() <= 180 {
        return joined;
    }
    let hash = joined.bytes().fold(0x811c9dc5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x01000193));
    let mut cut = 150;
    while !joined.is_char_boundary(cut) {
        cut -= 1;
    }
    format!("{} \u{2215} {hash:08x}", &joined[..cut])
}

/// Each document's place among the placeholders (`placement`), with the files a disc sheet names placed beside the sheet's
/// place as the sheet writes them, so a playlist's discs and a cue's tracks stay where the sheet finds them (as
/// `psx/Set/Game.m3u` naming `Disc 1/Game.cue`, which a deep folder's own place would move). Playlists first, then cue and gdi
/// sheets (whose own place a playlist may just have set).
fn places<'a>(documents: &'a [crate::document_library::Document], root_name: &str) -> HashMap<&'a str, String> {
    let mut place: HashMap<&str, String> = documents.iter().filter_map(|d| Some((d.relative.as_str(), placement(&d.relative, root_name)?))).collect();
    // In path order, so a document two sheets name (in different letters) gets the same place whatever order Android lists them.
    let mut refs = crate::document_library::sheet_files(documents);
    refs.sort();
    let by_relative: HashMap<&str, &str> = documents.iter().map(|d| (d.relative.as_str(), d.relative.as_str())).collect();
    for playlists in [true, false] {
        for (sheet, written, target) in &refs {
            let is_m3u = sheet.to_ascii_lowercase().ends_with(".m3u");
            let (Some(target), Some(sheet_at)) = (target, place.get(sheet.as_str()).cloned()) else { continue };
            if is_m3u != playlists {
                continue;
            }
            // "./Disc 2/Game.cue" is "Disc 2/Game.cue"; a name that leaves the sheet's folder or is hidden stays where it is.
            let written = written.replace('\\', "/").split('/').filter(|p| *p != ".").collect::<Vec<_>>().join("/");
            if written.starts_with('/') || !written.split('/').all(|p| !p.is_empty() && !p.starts_with('.')) {
                continue;
            }
            let dir = sheet_at.rsplit_once('/').map_or("", |(d, _)| d);
            if let Some(key) = by_relative.get(target.as_str()) {
                place.insert(*key, if dir.is_empty() { written } else { format!("{dir}/{written}") });
            }
        }
    }
    // Every document its own place, the same whatever order Android lists them in: in path order, the first
    // free one of its place, its whole path as one folder, that with a short hash of the path, then a counter. A place is
    // taken by a placeholder there, by a placeholder under it (it would need to be a folder) or by one where it needs a folder.
    let mut order: Vec<&str> = place.keys().copied().collect();
    order.sort();
    let (mut files, mut dirs): (std::collections::HashSet<String>, std::collections::HashSet<String>) = Default::default();
    let mut decided: HashMap<&str, String> = HashMap::new();
    for relative in order {
        let first = place[relative].clone();
        let system = first.split('/').next().unwrap_or_default().to_string();
        let parts: Vec<&str> = relative.split('/').collect();
        let (folders, file) = parts.split_at(parts.len() - 1);
        let folder = folder_name(if folders.is_empty() { &["\u{2215}"][..] } else { folders });
        let hash = relative.bytes().fold(0x811c9dc5u32, |h, b| (h ^ u32::from(b)).wrapping_mul(0x01000193));
        let free = |c: &str| !files.contains(c) && !dirs.contains(c) && ancestors(c).all(|a| !files.contains(a));
        let candidates = [first.clone(), format!("{system}/{folder}/{}", file[0]), format!("{system}/{folder} \u{2215} {hash:08x}/{}", file[0])];
        let chosen = candidates.into_iter().find(|c| free(c)).unwrap_or_else(|| {
            (2u32..).map(|n| format!("{system}/{folder} \u{2215} {hash:08x} \u{2215} {n}/{}", file[0])).find(|c| free(c)).unwrap_or_default()
        });
        files.insert(chosen.clone());
        dirs.extend(ancestors(&chosen).map(str::to_string));
        decided.insert(relative, chosen);
    }
    decided
}

/// The folders above a place ("a/b/c.gba" → "a/b", "a").
fn ancestors(path: &str) -> impl Iterator<Item = &str> {
    path.match_indices('/').map(move |(i, _)| &path[..i]).collect::<Vec<_>>().into_iter().rev()
}

/// The placeholders of a folder read through Android, made to match its listing (`documents`, as `PocketBase.scanLibrary`
/// lists it: paths under the folder). New files get one, gone files lose theirs, a changed sheet is written again;
/// nothing else is touched. The folder's entry in `index` gets the documents and the sheets' parts.
/// Returns whether any placeholder changed.
pub fn sync(data: &Path, index: &mut Index, tree: &str, documents: &[crate::document_library::Document]) -> std::io::Result<bool> {
    let (_, id) = tree_id(tree).ok_or_else(|| std::io::Error::other("not a folder"))?;
    let root = mirror_root(data, &id);
    std::fs::create_dir_all(&root)?;
    let root_name = id.rsplit(['/', ':']).find(|s| !s.is_empty()).unwrap_or_default().to_string();
    let mut changed = false;
    let mut files = BTreeMap::new();
    let mut placed_of: HashMap<&str, String> = HashMap::new();
    // Films and music get no placeholder, else `Videos/psx/Disc.cue` would stand on the PlayStation's shelf.
    let games: Vec<crate::document_library::Document> = documents.iter().filter(|d| !d.is_media()).cloned().collect();
    let place = places(&games, &root_name);
    for d in &games {
        let Some(at) = place.get(d.relative.as_str()).cloned() else { continue };
        // One place for two (a system's folder named twice, "gba" and "GBA", only on a case-sensitive card): the first keeps it.
        if files.contains_key(&at) {
            continue;
        }
        let path = root.join(&at);
        let text = d.sheet.as_bytes();
        // A BIOS file the view knows stands as big as Android lists it (sparse: no room on the device), so a file of a wrong
        // size counts as one in the BIOS checks too; as big as it should be while Android doesn't say (the copy checks it).
        let bios_size = at.starts_with("bios/").then(|| crate::document_library::bios_file(d.relative.rsplit('/').next().unwrap_or_default())).flatten().map(|(_, _, size)| u64::try_from(d.size).map_or(size as u64, |listed| listed.min(MAX_BIOS_PLACEHOLDER)));
        let want_len = bios_size.unwrap_or(text.len() as u64);
        let same = match std::fs::metadata(&path) {
            Ok(m) if m.is_file() && m.len() == want_len => bios_size.is_some() || std::fs::read(&path).is_ok_and(|b| b == text),
            _ => false,
        };
        if !same {
            if let Some(parent) = path.parent() {
                // A placeholder of an earlier listing where this one needs a folder (a game moved, its place given to a
                // folder): it goes first, else the folder can't be made and the sync stops before it prunes.
                for dir in parent.ancestors().take_while(|a| a.starts_with(&root) && *a != root) {
                    if dir.is_file() {
                        std::fs::remove_file(dir)?;
                        changed = true;
                    }
                }
                std::fs::create_dir_all(parent)?;
            }
            if path.is_dir() {
                std::fs::remove_dir_all(&path)?;
            }
            match bios_size {
                Some(size) => std::fs::File::create(&path)?.set_len(size)?,
                None => crate::fsutil::write_atomic(&path, text)?,
            }
            changed = true;
        }
        placed_of.insert(d.relative.as_str(), at.clone());
        files.insert(at, Doc { uri: d.uri.clone(), id: d.id.clone(), relative: d.relative.clone(), size: d.size });
    }
    changed |= prune(&root, &root, &files)?;
    let parts = crate::document_library::scan(games.clone())
        .into_iter()
        .filter(|g| !g.parts.is_empty())
        .filter_map(|g| Some((placed_of.get(g.relative.as_str())?.clone(), g.parts.iter().map(|p| (p.uri.clone(), p.name.clone())).collect())))
        .collect();
    let saves = collect_save_docs(documents);
    let folder = Folder { tree: tree.to_string(), id, documents: true, files, parts, saves };
    match index.folders.iter_mut().find(|f| f.tree == tree) {
        Some(f) => *f = folder,
        None => index.folders.push(folder),
    }
    Ok(changed)
}

/// Collects battery save documents from a SAF listing so migration and save import can plan
/// strictly read-only SAF transfers without re-scanning every time.
fn collect_save_docs(documents: &[crate::document_library::Document]) -> Vec<SaveDoc> {
    let mut out = Vec::new();
    for d in documents {
        if d.size == 0 {
            continue;
        }
        let norm = d.relative.replace('\\', "/");
        let parts: Vec<&str> = norm.split('/').collect();
        if parts.is_empty() || parts.iter().any(|p| p.is_empty() || p.starts_with('.') || matches!(*p, "." | "..")) {
            continue;
        }
        let Some(fname) = parts.last() else { continue };
        let Some((_, ext_raw)) = fname.rsplit_once('.') else { continue };
        let ext = ext_raw.to_ascii_lowercase();
        if !matches!(ext.as_str(), "srm" | "sav" | "rtc" | "dsv" | "mcr") {
            continue;
        }
        if parts[..parts.len() - 1].iter().any(|dir| {
            matches!(
                dir.to_ascii_lowercase().as_str(),
                "states" | "savestates" | "savestate" | "ppsspp_state" | "backup" | "backups"
            )
        }) {
            continue;
        }
        out.push(SaveDoc {
            relative: norm,
            size: d.size,
        });
    }
    out
}

/// Removes the placeholders under `dir` that `files` no longer has, and folders left empty. Whether any went.
fn prune(root: &Path, dir: &Path, files: &BTreeMap<String, Doc>) -> std::io::Result<bool> {
    let mut changed = false;
    for e in std::fs::read_dir(dir)?.flatten() {
        let path = e.path();
        let Ok(kind) = e.file_type() else { continue };
        if kind.is_dir() {
            changed |= prune(root, &path, files)?;
            if std::fs::read_dir(&path).is_ok_and(|mut d| d.next().is_none()) {
                std::fs::remove_dir(&path)?;
                changed = true;
            }
        } else {
            let relative = path.strip_prefix(root).ok().and_then(|p| p.to_str()).map(|p| p.replace('\\', "/"));
            if relative.is_none_or(|r| !files.contains_key(&r)) {
                std::fs::remove_file(&path)?;
                changed = true;
            }
        }
    }
    Ok(changed)
}

/// The view reads a folder by path: noted so (a folder read through Android before loses its placeholders).
pub fn keep_by_path(data: &Path, index: &mut Index, tree: &str) {
    let Some((_, id)) = tree_id(tree) else { return };
    match index.folders.iter_mut().find(|f| f.tree == tree) {
        Some(f) if !f.documents => {}
        Some(f) => {
            *f = Folder { tree: tree.to_string(), id: id.clone(), ..Default::default() };
            let _ = std::fs::remove_dir_all(mirror_root(data, &id));
        }
        None => index.folders.push(Folder { tree: tree.to_string(), id, ..Default::default() }),
    }
}

/// Safe relative path inside a picked root (no leading slash, no `.` or `..` segments).
fn safe_relative(rel: &str) -> Option<&Path> {
    let p = Path::new(rel);
    (!rel.is_empty() && p.components().all(|c| matches!(c, Component::Normal(_)))).then_some(p)
}

/// Builds the placeholder-to-real path remap for a document-backed folder. Returns `None` if any non-BIOS placeholder
/// lacks a safe relative path, so callers keep the folder in document mode instead of risking key loss.
fn upgrade_remap(data: &Path, folder: &Folder, real: &Path) -> Option<HashMap<PathBuf, PathBuf>> {
    let mirror = mirror_root(data, &folder.id);
    let mut remap = HashMap::with_capacity(folder.files.len());
    for (at, doc) in &folder.files {
        if at.starts_with("bios/") {
            continue;
        }
        let rel = safe_relative(&doc.relative)?;
        remap.insert(mirror.join(at), real.join(rel));
    }
    Some(remap)
}

/// Whether a single document-backed folder entry can be safely upgraded to direct path mode.
pub fn is_folder_upgradeable(folder: &Folder, can_read: bool, readable_root: impl Fn(&Path) -> bool) -> bool {
    is_folder_upgradeable_with(folder, can_read, real_path, readable_root)
}

fn is_folder_upgradeable_with(
    folder: &Folder,
    can_read: bool,
    real_of: impl Fn(&str) -> Option<PathBuf>,
    readable_root: impl Fn(&Path) -> bool,
) -> bool {
    if !can_read || !folder.documents {
        return false;
    }
    let Some((authority, id)) = tree_id(&folder.tree) else { return false };
    if authority != super::STORAGE_AUTHORITY {
        return false;
    }
    let Some(real) = real_of(&id) else { return false };
    if !readable_root(&real) {
        return false;
    }
    folder.files.iter().filter(|(at, _)| !at.starts_with("bios/")).all(|(_, doc)| safe_relative(&doc.relative).is_some())
}

/// Read-only check (safe off the UI thread) for document-backed folders that can now be read directly by path once All
/// files access is granted. Folders that are not a direct ROMs root (loose files, single system folder, deep trees) stay
/// in document mode.
pub fn upgradeable_folders(index: &Index, can_read: bool, readable_root: impl Fn(&Path) -> bool) -> Vec<String> {
    upgradeable_folders_with(index, can_read, real_path, readable_root)
}

pub fn upgradeable_folders_with(
    index: &Index,
    can_read: bool,
    real_of: impl Fn(&str) -> Option<PathBuf>,
    readable_root: impl Fn(&Path) -> bool,
) -> Vec<String> {
    if !can_read {
        return Vec::new();
    }
    index
        .folders
        .iter()
        .filter(|f| is_folder_upgradeable_with(f, can_read, &real_of, &readable_root))
        .map(|f| f.tree.clone())
        .collect()
}

/// Upgrades eligible document-backed folders to direct path mode once All files access is granted, migrating matching
/// keys in `favorites.json`, `recents.json`, `library.json`, and `shelf_space.json` atomically before flipping
/// `picked.json` and removing placeholders. Any I/O error leaves the folder in document mode so no player data is
/// silently lost.
pub fn upgrade_folders(data: &Path, trees: &[String]) -> bool {
    upgrade_folders_with(data, trees, real_path, games_root)
}

pub fn upgrade_folders_with(
    data: &Path,
    trees: &[String],
    real_of: impl Fn(&str) -> Option<PathBuf>,
    readable_root: impl Fn(&Path) -> bool,
) -> bool {
    upgrade_folders_inner(data, trees, real_of, readable_root, |data, remap| {
        crate::shelf_space::ShelfSpace::load(data).remap_paths(data, remap)
    })
}

fn upgrade_folders_inner(
    data: &Path,
    trees: &[String],
    real_of: impl Fn(&str) -> Option<PathBuf>,
    readable_root: impl Fn(&Path) -> bool,
    mut remap_shelf: impl FnMut(&Path, &HashMap<PathBuf, PathBuf>) -> std::io::Result<bool>,
) -> bool {
    if trees.is_empty() {
        return false;
    }
    let mut index = Index::load(data);
    let mut any_upgraded = false;
    for tree in trees {
        let Some(pos) = index.folders.iter().position(|f| f.tree == *tree && f.documents) else { continue };
        let Some((authority, id)) = tree_id(tree) else { continue };
        if authority != super::STORAGE_AUTHORITY {
            continue;
        }
        let Some(real) = real_of(&id) else { continue };
        if !readable_root(&real) {
            continue;
        }
        let Some(remap) = upgrade_remap(data, &index.folders[pos], &real) else { continue };
        if !remap.is_empty() {
            let mut favs = crate::favorites::Favorites::load(data);
            if let Err(e) = favs.remap_paths(&remap) {
                eprintln!("picked upgrade: favorites not migrated: {e}");
                continue;
            }
            let mut recents = crate::recents::Recents::load(data);
            if let Err(e) = recents.remap_paths(&remap) {
                eprintln!("picked upgrade: recents not migrated: {e}");
                continue;
            }
            let mut meta = crate::library_meta::LibraryMeta::load(data);
            if let Err(e) = meta.remap_paths(&remap) {
                eprintln!("picked upgrade: library not migrated: {e}");
                continue;
            }
            if let Err(e) = remap_shelf(data, &remap) {
                eprintln!("picked upgrade: shelf space not migrated: {e}");
                continue;
            }
        }
        let previous = index.folders[pos].clone();
        index.folders[pos] = Folder { tree: tree.clone(), id: id.clone(), ..Default::default() };
        if let Err(e) = index.save(data) {
            eprintln!("picked upgrade: picked.json not saved: {e}");
            index.folders[pos] = previous;
            continue;
        }
        let _ = std::fs::remove_dir_all(mirror_root(data, &id));
        any_upgraded = true;
    }
    any_upgraded
}

/// Forgets folders Android no longer lists (`trees`): their placeholders go, nothing on the device is touched.
pub fn forget_others(data: &Path, index: &mut Index, trees: &[String]) -> bool {
    let before = index.folders.len();
    let (keep, gone): (Vec<Folder>, Vec<Folder>) = std::mem::take(&mut index.folders).into_iter().partition(|f| trees.contains(&f.tree));
    index.folders = keep;
    for f in gone.iter().filter(|f| f.documents) {
        let _ = std::fs::remove_dir_all(mirror_root(data, &f.id));
    }
    index.folders.len() != before
}

/// A placeholder's document: its URI, its path under the picked folder, the parts a disc sheet names (`[(uri, name)]`) and
/// its document id (the player's key, read from the same `picked.json` as the URI). None for any other path, and for a
/// placeholder `picked.json` doesn't know (made by a listing still being saved).
pub fn document(data: &Path, index: &Index, path: &Path) -> Option<(String, String, Vec<(String, String)>, String)> {
    index.folders.iter().filter(|f| f.documents).find_map(|f| {
        let at = path.strip_prefix(mirror_root(data, &f.id)).ok()?.to_str()?.replace('\\', "/");
        let doc = f.files.get(&at)?;
        Some((doc.uri.clone(), doc.relative.clone(), f.parts.get(&at).cloned().unwrap_or_default(), doc.id.clone()))
    })
}

/// The folders shown: a picked folder that lies inside another picked one is left out (the outer one has its games).
fn shown(index: &Index) -> impl Iterator<Item = &Folder> {
    index.folders.iter().enumerate().filter(move |(i, f)| !index.folders.iter().enumerate().any(|(j, o)| j != *i && inside(&o.id, &f.id) && (o.id != f.id || j < *i))).map(|(_, f)| f)
}

/// The games folders the picked folders add to the view's: real paths for those read by path, placeholder folders for
/// those read through Android (each only while it is there).
pub fn roots(data: &Path, index: &Index) -> Vec<PathBuf> {
    shown(index).map(|f| if f.documents { Some(mirror_root(data, &f.id)) } else { real_path(&f.id) }).flatten().filter(|p| p.is_dir()).collect()
}

/// The real folders that a folder read through Android stands for: the view's own ROMs folders that lie inside one are
/// left out (`without_covered`), else the same games would stand twice once the access is given.
pub fn covered(index: &Index) -> Vec<PathBuf> {
    index.folders.iter().filter(|f| f.documents).filter_map(|f| real_path(&f.id)).collect()
}

/// `roots` without those inside a folder read through Android (`covered`).
pub fn without_covered(roots: Vec<PathBuf>, covered: &[PathBuf]) -> Vec<PathBuf> {
    roots.into_iter().filter(|r| !covered.iter().any(|c| r.starts_with(c))).collect()
}

/// Where the view has the game of a Mobile view's document id: its placeholder when a folder read through Android lists it,
/// none while such a folder holds it unlisted, else the file itself.
pub fn path_of_document(data: &Path, index: &Index, id: &str) -> Option<PathBuf> {
    // The folder on the shelf first: a picked folder inside another one isn't shown (`shown`).
    for f in shown(index).filter(|f| f.documents && inside(&f.id, id)) {
        if let Some((at, _)) = f.files.iter().find(|(_, d)| d.id == id) {
            return Some(mirror_root(data, &f.id).join(at));
        }
    }
    if index.folders.iter().any(|f| f.documents && inside(&f.id, id)) {
        return None;
    }
    real_path(id).filter(|p| p.parent().is_some() && split_id(id).is_some_and(|(_, i)| !i.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::document_library::Document;
    use crate::testutil::TestDir;

    const TREE: &str = "content://com.android.externalstorage.documents/tree/primary%3AROMs";

    fn doc_in(tree_id: &str, relative: &str, sheet: &str) -> Document {
        let id = format!("{tree_id}/{relative}");
        Document {
            uri: format!("content://com.android.externalstorage.documents/tree/x/document/{}", id.replace(':', "%3A").replace('/', "%2F")),
            id,
            authority: super::super::STORAGE_AUTHORITY.into(),
            relative: relative.into(),
            root_name: tree_id.rsplit(['/', ':']).next().unwrap_or_default().into(),
            sheet: sheet.into(),
            size: 1000,
        }
    }
    fn doc(relative: &str, sheet: &str) -> Document {
        doc_in("primary:ROMs", relative, sheet)
    }

    #[test]
    fn tree_uris_name_their_folder_on_the_device() {
        assert_eq!(tree_id(TREE), Some((super::super::STORAGE_AUTHORITY.to_string(), "primary:ROMs".to_string())));
        let card = "content://com.android.externalstorage.documents/tree/1234-ABCD%3AGames%2FRetro";
        assert_eq!(real_path(&tree_id(card).unwrap().1), Some(PathBuf::from("/storage/1234-ABCD/Games/Retro")));
        assert_eq!(real_path("primary:"), Some(PathBuf::from("/storage/emulated/0")));
        assert_eq!(real_path("primary:../data"), None, "never out of the volume");
        assert_eq!(tree_id("content://x/document/primary%3AROMs"), None);
        assert_eq!(tree_id("content://x/tree/%E"), None);
        assert_ne!(mirror_root(Path::new("/d"), "primary:ROMs"), mirror_root(Path::new("/d"), "1234-ABCD:ROMs"), "two folders of one name apart");
        assert!(mirror_root(Path::new("/d"), "primary:Games & ROMs").to_str().unwrap().chars().all(|c| c != '&' && c != ' '), "no XML marks in the system list");
    }

    /// Films and music in a folder read through Android stand on no console's shelf, also when an earlier listing had put
    /// them there. `gba/Music` is the console's.
    #[test]
    fn films_and_music_get_no_placeholder() {
        let dir = TestDir::new("picked-media");
        let data = dir.join("data");
        let cue = "FILE \"Disc.bin\" BINARY";
        let film = [doc("Videos/psx/Disc.cue", cue), doc("Videos/psx/Disc.bin", ""), doc("Videos/gba/x.gba", ""), doc("Music/snes/y.sfc", "")];
        let games = [doc("psx/Game.cue", "FILE \"Game.bin\" BINARY"), doc("psx/Game.bin", ""), doc("gba/Music/Song Maker.gba", "")];
        let mut index = Index::default();
        let mirror = mirror_root(&data, "primary:ROMs");
        std::fs::create_dir_all(mirror.join("psx")).unwrap();
        std::fs::write(mirror.join("psx/Disc.cue"), cue).unwrap();
        let all: Vec<Document> = film.iter().chain(&games).cloned().collect();
        assert!(sync(&data, &mut index, TREE, &all).unwrap());
        let placed: Vec<&str> = index.folders[0].files.keys().map(String::as_str).collect();
        assert_eq!(placed, ["gba/Music/Song Maker.gba", "psx/Game.bin", "psx/Game.cue"]);
        assert!(!mirror.join("psx/Disc.cue").exists(), "the earlier listing's placeholder goes");
        assert_eq!(index.folders[0].parts.keys().collect::<Vec<_>>(), ["psx/Game.cue"]);
    }

    /// The console's own folder chosen: a disc in its `Music` keeps its tracks.
    #[test]
    fn a_chosen_console_folder_keeps_the_tracks_of_a_disc_in_its_music() {
        let dir = TestDir::new("picked-own-music");
        let (data, mut index) = (dir.join("data"), Index::default());
        let (tree, id) = ("content://com.android.externalstorage.documents/tree/primary%3AROMs%2Fpsx", "primary:ROMs/psx");
        let own = [doc_in(id, "Music/Game.cue", "FILE \"Track.bin\" BINARY"), doc_in(id, "Music/Track.bin", "")];
        sync(&data, &mut index, tree, &own).unwrap();
        let (_, _, parts, _) = document(&data, &index, &mirror_root(&data, id).join("psx/Music/Game.cue")).expect("the game is on the shelf");
        assert_eq!(parts, [(own[1].uri.clone(), "Track.bin".to_string())], "its track is copied beside it at the start");
    }

    /// A ROMs folder the view can read is read where it is; without access, or a folder that is no ROMs folder (one system's
    /// folder, games loose in Download), through Android, and so it stays while the view can't read it as before. A folder read
    /// by path that the view can't read any more is read through Android. Another app's storage is refused.
    #[test]
    fn a_folder_is_read_by_path_when_it_can_be_and_through_android_otherwise() {
        let data = Path::new("/d");
        let mut index = Index::default();
        let mirror = mirror_root(data, "primary:ROMs");
        assert_eq!(mode(data, &index, TREE, |_| true), Ok(Mode::Path(PathBuf::from("/storage/emulated/0/ROMs"))));
        assert_eq!(mode(data, &index, TREE, |_| false), Ok(Mode::Documents(mirror.clone())));
        index.folders.push(Folder { tree: TREE.into(), id: "primary:ROMs".into(), documents: true, ..Default::default() });
        assert_eq!(mode(data, &index, TREE, |_| true), Ok(Mode::Documents(mirror.clone())), "stays read through Android");
        index.folders[0].documents = false;
        assert_eq!(mode(data, &index, TREE, |_| false), Ok(Mode::Documents(mirror)), "access taken back: through Android");
        let drive = "content://com.google.android.apps.docs.storage/tree/abc";
        assert_eq!(mode(data, &index, drive, |_| true), Err(Refused::OtherApp));
    }

    /// As the Mobile view sorted games by the nearest folder named for a system, else by the picked
    /// folder's name, else by the file type, at any depth. The placeholders stand so, each in its system's folder, at most one
    /// folder below it: a picked `GBA` folder, games loose in Download and a game three folders deep all reach the shelf.
    #[test]
    fn placeholders_stand_in_their_systems_folder_as_the_mobile_view_sorted_them() {
        assert_eq!(placement("gba/Golden Sun.gba", "ROMs").as_deref(), Some("gba/Golden Sun.gba"));
        assert_eq!(placement("Golden Sun.gba", "GBA").as_deref(), Some("gba/Golden Sun.gba"), "a system's folder picked itself");
        assert_eq!(placement("Tetris.gb", "Download").as_deref(), Some("gb/Tetris.gb"), "loose: by its type");
        assert_eq!(placement("Nintendo/SNES/RPG/Chrono Trigger.sfc", "Games").as_deref(), Some("snes/RPG/Chrono Trigger.sfc"));
        assert_eq!(placement("psx/Final Fantasy VII/Disc 1/FF7.cue", "ROMs").as_deref(), Some("psx/Final Fantasy VII \u{2215} Disc 1/FF7.cue"), "one folder below the system's");
        assert_eq!(placement("psx/Final Fantasy VII/Disc 1/FF7 (Track 1).bin", "ROMs").as_deref(), Some("psx/Final Fantasy VII \u{2215} Disc 1/FF7 (Track 1).bin"), "the sheet's tracks beside it");
        assert_ne!(placement("gba/A/USA/Game.gba", "ROMs"), placement("gba/A \u{2215} USA/Game.gba", "ROMs"), "unambiguous");
        assert_ne!(placement("gba/A/USA/Game.gba", "ROMs"), placement("gba/B/USA/Game.gba", "ROMs"));
        assert_eq!(placement("bios/dc/dc_boot.bin", "ROMs").as_deref(), Some("bios/dc/dc_boot.bin"));
        assert_eq!(placement("dc/dc_boot.bin", "BIOS").as_deref(), Some("bios/dc/dc_boot.bin"), "the bios folder picked itself: dc is no system there");
        assert_eq!(placement("us_scd1_9210.bin", "bios").as_deref(), Some("bios/us_scd1_9210.bin"));
        assert_eq!(placement("gba/media/Golden Sun.png", "ROMs"), None, "no picture placeholders");
        assert_eq!(placement("notes.txt", "Download"), None);
        assert_eq!(placement("gba/.hidden.gba", "ROMs"), None);
        assert_eq!(placement("../escape.gba", "ROMs"), None, "a provider's .. never leaves the folder");
    }

    /// A "_" folder the shelf skips gets a name it reads; a playlist's discs stay where it names them; a very
    /// deep path gets a bounded folder name, the same every time.
    #[test]
    fn skipped_names_playlists_and_long_paths_still_reach_the_shelf() {
        assert_eq!(placement("gba/_Japan/Game.gba", "ROMs").as_deref(), Some("gba/\u{ff3f}Japan/Game.gba"));
        let m3u = "Disc 1/Game.cue\nDisc 2/Game.cue\n";
        let cue = "FILE \"Game.bin\" BINARY\n";
        let docs = vec![doc("psx/Set/Game.m3u", m3u), doc("psx/Set/Disc 1/Game.cue", cue), doc("psx/Set/Disc 1/Game.bin", ""), doc("psx/Set/Disc 2/Game.cue", cue), doc("psx/Set/Disc 2/Game.bin", "")];
        let at = places(&docs, "ROMs");
        assert_eq!(at["psx/Set/Game.m3u"], "psx/Set/Game.m3u");
        assert_eq!(at["psx/Set/Disc 1/Game.cue"], "psx/Set/Disc 1/Game.cue", "where the playlist names it");
        assert_eq!(at["psx/Set/Disc 2/Game.bin"], "psx/Set/Disc 2/Game.bin", "and the cue's track beside it");
        // A playlist naming its disc as "./Disc 2/Game.cue".
        let dot = vec![doc("psx/Set/Game.m3u", "./Disc 2/Game.cue\n"), doc("psx/Set/Disc 2/Game.cue", cue), doc("psx/Set/Disc 2/Game.bin", "")];
        assert_eq!(places(&dot, "ROMs")["psx/Set/Disc 2/Game.cue"], "psx/Set/Disc 2/Game.cue");
        // Two folders of one system, the same file name: both stay, whatever order Android lists them in.
        let a = vec![doc("gba/Game.gba", ""), doc("gameboyadvance/Game.gba", "")];
        let b: Vec<_> = a.iter().rev().cloned().collect();
        let (pa, pb) = (places(&a, "ROMs"), places(&b, "ROMs"));
        assert_ne!(pa["gba/Game.gba"], pa["gameboyadvance/Game.gba"]);
        assert_eq!(pa, pb, "the same places in either order");
        // A folder named like another's fallback, a folder named like a game file: every place its own.
        let odd = vec![doc("gba/Game.gba", ""), doc("gameboyadvance/Game.gba", ""), doc("gba/gameboyadvance/Game.gba", ""), doc("gba/A.gba", ""), doc("gameboyadvance/A.gba/Other.gba", "")];
        for order in [odd.clone(), odd.iter().rev().cloned().collect()] {
            let at = places(&order, "ROMs");
            let all: std::collections::HashSet<&String> = at.values().collect();
            assert_eq!(all.len(), odd.len(), "{at:?}");
            for p in at.values() {
                assert!(!at.values().any(|q| q.starts_with(&format!("{p}/"))), "{p} is a file and a folder: {at:?}");
            }
            assert_eq!(at, places(&odd, "ROMs"));
        }
        let long = format!("gba/{}/{}/Game.gba", "a".repeat(130), "b".repeat(130));
        let name = placement(&long, "ROMs").unwrap();
        assert!(name.split('/').all(|c| c.len() <= 200), "{name}");
        assert_eq!(placement(&long, "ROMs").unwrap(), name, "the same every time");
    }

    /// The placeholders follow the folder: games, a disc sheet with its text, a BIOS as big as it is; a game gone from the
    /// folder loses its placeholder; each knows its document (key and start).
    #[test]
    fn placeholders_follow_the_folders_listing() {
        let data = TestDir::new("picked-sync");
        let mut index = Index::default();
        let cue = "FILE \"Game (Track 1).bin\" BINARY\n  TRACK 01 MODE2/2352\n";
        let list = vec![
            doc("gba/Ace Combat.gba", ""),
            doc("psx/Game.cue", cue),
            doc("psx/Game (Track 1).bin", ""),
            doc("gba/media/Ace Combat.png", ""),
            Document { size: 512 << 10, ..doc("bios/scph5501.bin", "") },
        ];
        assert!(sync(&data, &mut index, TREE, &list).unwrap());
        let root = mirror_root(&data, "primary:ROMs");
        assert!(root.join("gba/Ace Combat.gba").is_file());
        assert_eq!(std::fs::read_to_string(root.join("psx/Game.cue")).unwrap(), cue);
        assert!(!root.join("gba/media").exists(), "no picture placeholders");
        assert_eq!(std::fs::metadata(root.join("bios/scph5501.bin")).unwrap().len(), 524288, "a BIOS as big as it is");
        let (uri, relative, parts, id) = document(&data, &index, &root.join("psx/Game.cue")).unwrap();
        assert_eq!(id, "primary:ROMs/psx/Game.cue");
        assert!(uri.contains("Game.cue") && relative == "psx/Game.cue", "{relative}");
        assert_eq!(parts.len(), 1, "the sheet's track goes with it: {parts:?}");
        assert_eq!(ids_of(&data, &index).get(&root.join("gba/Ace Combat.gba")).map(|(id, _)| id.as_str()), Some("primary:ROMs/gba/Ace Combat.gba"), "the Mobile view's document, the player's key");
        assert!(!sync(&data, &mut index, TREE, &list).unwrap(), "the same listing changes nothing");
        assert!(sync(&data, &mut index, TREE, &list[1..]).unwrap());
        assert!(!root.join("gba/Ace Combat.gba").exists() && !root.join("gba").exists(), "gone with its folder");
        assert!(root.join("psx/Game.cue").is_file());
        assert_eq!(document(&data, &index, Path::new("/storage/emulated/0/ROMs/psx/Game.cue")), None);
        assert_eq!(document(&data, &index, &root.join("psx/Unknown.cue")), None, "a placeholder the index doesn't know starts nothing");
    }

    /// A Mobile view's game in a folder read through Android is its placeholder; one that folder doesn't list (yet) is none
    /// (its history and star wait); any other its file. The view's own ROMs folder inside such a folder is left out, and a
    /// picked folder inside another picked one adds nothing, so no game stands twice.
    #[test]
    fn documents_find_their_game_and_no_game_stands_twice() {
        let data = TestDir::new("picked-twice");
        let mut index = Index::default();
        sync(&data, &mut index, TREE, &[doc("gba/x.gba", "")]).unwrap();
        let inner = "content://com.android.externalstorage.documents/tree/primary%3AROMs%2Fgba";
        sync(&data, &mut index, inner, &[doc_in("primary:ROMs/gba", "x.gba", "")]).unwrap();
        assert_eq!(roots(&data, &index), vec![mirror_root(&data, "primary:ROMs")], "the outer folder only");
        assert_eq!(path_of_document(&data, &index, "primary:ROMs/gba/x.gba"), Some(mirror_root(&data, "primary:ROMs").join("gba/x.gba")));
        assert_eq!(path_of_document(&data, &index, "primary:ROMs/gba/missing.gba"), None, "not listed: waits");
        assert_eq!(path_of_document(&data, &index, "1234-ABCD:roms/gba/x.gba"), Some(PathBuf::from("/storage/1234-ABCD/roms/gba/x.gba")));
        assert_eq!(path_of_document(&data, &index, "primary:ROMsX/gba/x.gba"), Some(PathBuf::from("/storage/emulated/0/ROMsX/gba/x.gba")), "a sibling with a longer name is no child");
        let own = vec![PathBuf::from("/storage/emulated/0/ROMs"), PathBuf::from("/storage/1234-ABCD/roms")];
        assert_eq!(without_covered(own, &covered(&index)), vec![PathBuf::from("/storage/1234-ABCD/roms")]);
    }

    /// A picked folder is read by path only when the shelf would show every game in it that way; a loose game,
    /// a game two folders below its system's or in a folder of another name, or an alias name for a system's folder sends
    /// it through Android, which sorts them all.
    #[test]
    fn a_folder_is_read_by_path_only_when_the_shelf_shows_all_its_games_so() {
        let make = |name: &str, files: &[&str]| {
            let d = TestDir::new(name);
            for f in files {
                let p = d.join(f);
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, "").unwrap();
            }
            d
        };
        assert!(games_root(&make("gr-ok", &["gba/Golden Sun.gba", "psx/FF7/FF7.cue", "bios/scph5501.bin", "notes.txt"])));
        assert!(!games_root(&make("gr-bios-in", &["BIOS/fds/disksys.rom"]).join("BIOS")), "a bios folder is no games folder");
        assert!(!games_root(&make("gr-loose", &["gba/Golden Sun.gba", "Tetris.gb"])), "a loose game");
        assert!(!games_root(&make("gr-deep", &["gba/A/USA/Game.gba"])), "two folders below the system's");
        assert!(!games_root(&make("gr-other", &["gba/x.gba", "Nintendo/SNES/Game.sfc"])), "in a folder of another name");
        assert!(!games_root(&make("gr-alias", &["Game Boy Advance/x.gba"])), "an alias name");
        assert!(!games_root(&make("gr-none", &["Download/x.txt"])), "no system's folder");
        assert!(!games_root(&make("gr-underscore", &["gba/_Japan/Game.gba"])), "a folder the shelf skips");
    }

    /// The `bios` folder itself picked: before, `dc` in it became Dreamcast's games folder and the other files stood nowhere
    /// the player looks. Only a `bios` folder inside a picked one was tested. Each file it takes is handed over as its document.
    #[test]
    fn a_picked_bios_folder_reaches_the_player() {
        let data = TestDir::new("picked-bios");
        let (tree, id) = ("content://com.android.externalstorage.documents/tree/primary%3AEmu%2FBIOS", "primary:Emu/BIOS");
        let file = |relative: &str, size: i64| Document { size, ..doc_in(id, relative, "") };
        let list = [file("US_SCD1_9210.BIN", 128 << 10), file("dc/dc_boot.bin", 2 << 20), file("dc/dc_flash.bin", 128 << 10), file("scph5501.bin", -1),
            // Of a wrong size: too short, empty, far too long for some file systems.
            file("saturn_bios.bin", 1000), file("sega_101.bin", 0), file("mpr-17933.bin", i64::MAX), file("bios_CD_U.bin", 1000)];
        let mut index = Index::default();
        sync(&data, &mut index, tree, &list).unwrap();
        let roots = roots(&data, &index);
        let given = |system: &str| {
            let mut out: Vec<(String, String)> = super::super::bios_files(system, &roots).into_iter().map(|(file, name)| (name, document(&data, &index, &file).expect("its document").1)).collect();
            out.sort();
            out
        };
        let pair = |a: &str, b: &str| (a.to_string(), b.to_string());
        assert_eq!(given("segacd"), [pair("bios_CD_U.bin", "US_SCD1_9210.BIN")], "the right one, not the short one of the player's name");
        assert_eq!(given("dreamcast"), [pair("dc/dc_boot.bin", "dc/dc_boot.bin"), pair("dc/dc_flash.bin", "dc/dc_flash.bin")]);
        assert_eq!(given("psx"), [pair("scph5501.bin", "scph5501.bin")], "Android didn't say its size: the copy checks it");
        assert_eq!(given("saturn"), [], "no file of a wrong size");
        assert!(!sync(&data, &mut index, tree, &list).unwrap(), "the same listing changes nothing");
        // The short file is replaced by a whole one: the next listing has it.
        sync(&data, &mut index, tree, &[file("saturn_bios.bin", 512 << 10)]).unwrap();
        assert_eq!(super::super::bios_files("saturn", &roots).len(), 1);
    }

    /// A placeholder file of an earlier listing where a game now needs a folder is replaced, the sync goes on.
    #[test]
    fn an_old_placeholder_where_a_folder_is_needed_now_gives_way() {
        let data = TestDir::new("picked-file-to-folder");
        let mut index = Index::default();
        sync(&data, &mut index, TREE, &[doc("gba/A.gba", "")]).unwrap();
        let root = mirror_root(&data, "primary:ROMs");
        assert!(root.join("gba/A.gba").is_file());
        sync(&data, &mut index, TREE, &[doc("gameboyadvance/A.gba/Other.gba", "")]).expect("the sync goes on");
        assert!(root.join("gba/A.gba/Other.gba").is_file(), "{:?}", index.folders[0].files.keys().collect::<Vec<_>>());
    }

    /// Before, Continue on a game of a folder read through Android said "its file is empty (0 bytes)" and
    /// never started; covers skip empty files too. A placeholder is no empty game; any other empty file still is.
    #[test]
    fn a_placeholder_is_no_empty_game() {
        let data = TestDir::new("picked-not-empty");
        let _guard = with_test_data(&data);
        let mut index = Index::default();
        let empty_doc = Document { size: 0, ..doc("gba/Cut Off.gba", "") };
        sync(&data, &mut index, TREE, &[doc("gba/Golden Sun.gba", ""), empty_doc]).unwrap();
        index.save(&data).unwrap();
        let placeholder = mirror_root(&data, "primary:ROMs").join("gba/Golden Sun.gba");
        assert!(is_placeholder(&placeholder) && std::fs::metadata(&placeholder).unwrap().len() == 0);
        assert_eq!(placeholder_size(&placeholder), Some(1000), "the size Android listed");
        assert!(!crate::fsutil::is_empty_file(&placeholder), "a placeholder starts");
        assert!(crate::library_cache::empty_game("Golden Sun", &placeholder).is_none());
        // A document Android lists with no bytes is an empty game, as a file would be.
        let cut_off = mirror_root(&data, "primary:ROMs").join("gba/Cut Off.gba");
        assert!(crate::fsutil::is_empty_file(&cut_off), "Android said 0 bytes");
        let empty = data.join("empty.gba");
        std::fs::write(&empty, "").unwrap();
        assert!(crate::fsutil::is_empty_file(&empty), "a real empty file still is one");
    }

    /// PICO-8 carts come as `.p8` and as pictures (`.p8.png`). Both reach the PICO-8 shelf by either way in: a folder read
    /// through Android (placeholders, a loose cart in Download too) and a ROMs folder read where it is. A plain picture
    /// beside them (`cover.png`) is never a game on either. Before, the folder import dropped `.p8.png` carts and the
    /// folder read by path listed every `.png` of `pico-8`, covers included.
    #[test]
    fn pico8_carts_reach_the_shelf_by_both_ways_in_and_covers_never_do() {
        let shelf = |root: &Path| -> Vec<String> {
            let dir = TestDir::new("pico8-es");
            let cfg = dir.join("es_systems.cfg");
            std::fs::write(&cfg, crate::play_route_cfg::es_systems(&[root.to_path_buf()])).unwrap();
            let systems = crate::library::load(&cfg).unwrap();
            let mut files: Vec<String> = systems.iter().flat_map(|s| s.games.iter().map(move |g| format!("{}/{}", s.name, g.path.file_name().unwrap().to_string_lossy()))).collect();
            files.sort();
            files
        };
        // Through Android: the placeholders of the picked folder are what the shelf reads.
        let data = TestDir::new("picked-pico8");
        let mut index = Index::default();
        let list = vec![doc("pico-8/Celeste.p8", ""), doc("pico-8/Pico_Kart.p8.png", ""), doc("pico-8/cover.png", ""), doc("Download/Micro.p8.png", ""), doc("Download/cover.png", "")];
        sync(&data, &mut index, TREE, &list).unwrap();
        let mirror = mirror_root(&data, "primary:ROMs");
        assert_eq!(shelf(&mirror), ["pico-8/Celeste.p8", "pico-8/Micro.p8.png", "pico-8/Pico_Kart.p8.png"]);
        // By path: the same files in a ROMs folder the view can read.
        let roms = TestDir::new("direct-pico8");
        for f in ["pico-8/Celeste.p8", "pico-8/Pico_Kart.p8.png", "pico-8/cover.png", "gba/Golden Sun.gba"] {
            let p = roms.join(f);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, "cart").unwrap();
        }
        assert!(games_root(&roms), "a ROMs folder with carts in its pico-8 folder is read where it is");
        assert_eq!(shelf(&roms), ["gba/Golden Sun.gba", "pico-8/Celeste.p8", "pico-8/Pico_Kart.p8.png"]);
        // A cart loose beside the system folders is a game the shelf would miss there: the folder goes through Android.
        std::fs::write(roms.join("Micro.p8.png"), "cart").unwrap();
        assert!(!games_root(&roms), "a loose cart");
    }

    #[test]
    fn a_folder_android_no_longer_lists_loses_its_placeholders_only() {
        let data = TestDir::new("picked-forget");
        let mut index = Index::default();
        sync(&data, &mut index, TREE, &[doc("gba/a.gba", "")]).unwrap();
        assert!(forget_others(&data, &mut index, &[]));
        assert!(index.folders.is_empty() && !mirror_root(&data, "primary:ROMs").exists());
    }

    #[test]
    fn count_distinguishes_path_folders_from_document_folders() {
        let data = TestDir::new("picked-count");
        assert_eq!(count(&data), (0, 0), "no picked.json yet");

        let mut index = Index::default();
        keep_by_path(&data, &mut index, TREE);
        index.save(&data).unwrap();
        assert_eq!(count(&data), (1, 0), "path-backed folder is not read through Android documents");

        sync(&data, &mut index, TREE, &[doc("gba/a.gba", "")]).unwrap();
        index.save(&data).unwrap();
        assert_eq!(count(&data), (1, 1), "synced folder is read through Android documents");

        let other = "content://com.android.externalstorage.documents/tree/primary%3AGames";
        sync(&data, &mut index, other, &[]).unwrap();
        index.save(&data).unwrap();
        assert_eq!(count(&data), (2, 2), "an empty picked SAF folder still counts as document-backed");

        assert!(forget_others(&data, &mut index, &[]));
        index.save(&data).unwrap();
        assert_eq!(count(&data), (0, 0), "forgotten folders return count to zero");
    }

    #[test]
    fn upgrade_folders_migrates_saf_roms_root_and_preserves_user_keys_atomically() {
        let data = TestDir::new("picked-upgrade-data");
        let real = TestDir::new("picked-upgrade-roms");
        for rel in ["gba/Golden Sun.gba", "snes/Chrono Trigger.sfc", "bios/scph5501.bin"] {
            let p = real.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(&p, b"rom-bytes").unwrap();
        }
        let mut index = Index::default();
        sync(
            &data,
            &mut index,
            TREE,
            &[doc("gba/Golden Sun.gba", ""), doc("snes/Chrono Trigger.sfc", ""), doc("bios/scph5501.bin", "")],
        )
        .unwrap();
        index.save(&data).unwrap();

        let mirror = mirror_root(&data, "primary:ROMs");
        let old_gba = mirror.join("gba/Golden Sun.gba");
        let old_snes = mirror.join("snes/Chrono Trigger.sfc");
        let new_gba = real.join("gba/Golden Sun.gba");
        let new_snes = real.join("snes/Chrono Trigger.sfc");

        // Populate favorites, recents, and library metadata (status, note, rating, curator stickers, case stickers, preferred)
        // under the placeholder paths.
        let mut favs = crate::favorites::Favorites::load(&data);
        assert!(favs.toggle("gba", "Golden Sun", &old_gba).unwrap());
        let mut recents = crate::recents::Recents::load(&data);
        recents.record("gba", "Golden Sun", &old_gba, 420);
        recents.record("snes", "Chrono Trigger", &old_snes, 180);
        let mut meta = crate::library_meta::LibraryMeta::load(&data);
        meta.set_status(&old_gba, crate::library_meta::Status::Playing).unwrap();
        meta.set_note(&old_gba, "Lighthouse dungeon").unwrap();
        meta.set_rating(&old_gba, 5).unwrap();
        let sticker_id = meta.add_sticker("RPGs").unwrap();
        meta.toggle_sticker(&old_gba, sticker_id).unwrap();
        meta.set_case_stickers(
            &old_gba,
            crate::case_stickers::CaseStickers { completed: true, favourite: true, goty: Some(2001), ..Default::default() },
        )
        .unwrap();
        meta.set_preferred("Q12345", &old_gba).unwrap();
        let mut space = crate::shelf_space::ShelfSpace::default();
        space.switch_on(10, [old_snes.clone(), old_gba.clone()]);
        space.save(&data).unwrap();

        let real_of = |id: &str| (id == "primary:ROMs").then(|| real.to_path_buf());

        // While All files access is denied, nothing is eligible to upgrade.
        assert!(upgradeable_folders_with(&index, false, real_of, games_root).is_empty());

        // Once All files access is granted, the ROMs root upgrades cleanly and migrates every key.
        let eligible = upgradeable_folders_with(&index, true, real_of, games_root);
        assert_eq!(eligible, vec![TREE.to_string()]);
        assert!(upgrade_folders_with(&data, &eligible, real_of, games_root));

        let upgraded = Index::load(&data);
        assert_eq!(upgraded.folder(TREE).map(|f| f.documents), Some(false), "upgraded folder leaves document mode");
        assert!(!mirror.exists(), "old placeholder directory is removed after upgrade");

        let favs_after = crate::favorites::Favorites::load(&data);
        assert!(favs_after.contains(&new_gba) && !favs_after.contains(&old_gba), "{:?}", favs_after.list);

        let recents_after = crate::recents::Recents::load(&data);
        let r_gba = recents_after.list.iter().find(|r| r.path == new_gba).expect("gba recent migrated");
        assert_eq!(r_gba.play_secs, 420);
        let r_snes = recents_after.list.iter().find(|r| r.path == new_snes).expect("snes recent migrated");
        assert_eq!(r_snes.play_secs, 180);
        assert!(recents_after.list.iter().all(|r| r.path != old_gba && r.path != old_snes));

        let meta_after = crate::library_meta::LibraryMeta::load(&data);
        let g = meta_after.get(&new_gba);
        assert_eq!(g.status, crate::library_meta::Status::Playing);
        assert_eq!(g.note, "Lighthouse dungeon");
        assert_eq!(g.rating, 5);
        assert_eq!(g.stickers, vec![sticker_id]);
        assert!(g.case.completed && g.case.favourite && g.case.goty == Some(2001));
        assert_eq!(meta_after.preferred().get("Q12345").map(String::as_str), Some(new_gba.to_string_lossy().as_ref()));
        assert_eq!(meta_after.get(&old_gba), crate::library_meta::GameMeta::default(), "old placeholder key removed");

        let space_after = crate::shelf_space::ShelfSpace::load(&data);
        assert_eq!(space_after.limit, Some(10));
        assert_eq!(space_after.shelf, vec![new_snes.clone(), new_gba.clone()], "shelf order and limit preserved");
        assert!(space_after.on_shelf(&new_gba) && space_after.on_shelf(&new_snes));
        assert!(!space_after.on_shelf(&old_gba) && !space_after.on_shelf(&old_snes));

        // Second run is an idempotent no-op.
        assert!(!upgrade_folders_with(&data, &eligible, real_of, games_root));
    }

    #[test]
    fn upgrade_folders_keeps_non_roms_roots_and_unsafe_relatives_in_document_mode() {
        let data = TestDir::new("picked-upgrade-stay-data");
        let loose = TestDir::new("picked-upgrade-loose");
        std::fs::write(loose.join("Tetris.gb"), b"gb").unwrap();
        let download_tree = "content://com.android.externalstorage.documents/tree/primary%3ADownload";
        let mut index = Index::default();
        sync(&data, &mut index, download_tree, &[doc_in("primary:Download", "Tetris.gb", "")]).unwrap();
        index.save(&data).unwrap();

        let mirror = mirror_root(&data, "primary:Download");
        let old_gb = mirror.join("gb/Tetris.gb");
        let mut favs = crate::favorites::Favorites::load(&data);
        favs.toggle("gb", "Tetris", &old_gb).unwrap();
        let mut space = crate::shelf_space::ShelfSpace::default();
        space.switch_on(10, [old_gb.clone()]);
        space.save(&data).unwrap();

        let real_of = |id: &str| (id == "primary:Download").then(|| loose.to_path_buf());
        // Loose games fail games_root and must remain safely in document mode with keys untouched.
        assert!(upgradeable_folders_with(&index, true, real_of, games_root).is_empty());
        assert!(!upgrade_folders_with(&data, &[download_tree.to_string()], real_of, games_root));
        assert_eq!(Index::load(&data).folder(download_tree).map(|f| f.documents), Some(true));
        assert!(crate::favorites::Favorites::load(&data).contains(&old_gb));
        assert_eq!(crate::shelf_space::ShelfSpace::load(&data).shelf, vec![old_gb]);

        // Unsafe relative paths are also refused.
        let mut bad = Index::default();
        let mut files = BTreeMap::new();
        files.insert("gba/x.gba".into(), Doc { uri: "u".into(), id: "primary:ROMs/x.gba".into(), relative: "../escape.gba".into(), size: 1 });
        bad.folders.push(Folder { tree: TREE.into(), id: "primary:ROMs".into(), documents: true, files, parts: BTreeMap::new(), saves: Vec::new() });
        assert!(upgradeable_folders_with(&bad, true, |_| Some(loose.to_path_buf()), |_| true).is_empty());
    }

    #[test]
    fn upgrade_folders_keeps_document_mode_when_shelf_space_cannot_be_saved() {
        let data = TestDir::new("picked-upgrade-shelf-err-data");
        let real = TestDir::new("picked-upgrade-shelf-err-real");
        std::fs::create_dir_all(real.join("gba")).unwrap();
        std::fs::write(real.join("gba/Golden Sun.gba"), b"rom").unwrap();

        let mut index = Index::default();
        sync(&data, &mut index, TREE, &[doc_in("primary:ROMs", "Golden Sun.gba", "gba")]).unwrap();
        index.save(&data).unwrap();

        let mirror = mirror_root(&data, "primary:ROMs");
        let old_gba = mirror.join("gba/Golden Sun.gba");
        let mut space = crate::shelf_space::ShelfSpace::default();
        space.switch_on(10, [old_gba.clone()]);
        space.save(&data).unwrap();

        // If saving shelf_space.json fails (e.g. ENOSPC / EROFS), the folder must stay in document mode with
        // placeholders and shelf_space.json untouched.
        let real_of = |id: &str| (id == "primary:ROMs").then(|| real.to_path_buf());
        let refused = data.join("shelf_space.json");
        let upgraded = upgrade_folders_inner(&data, &[TREE.to_string()], real_of, games_root, |dir, remap| {
            let mut space = crate::shelf_space::ShelfSpace::load(dir);
            // A regular file as the target directory always fails with ENOTDIR, even as root in containers.
            space.remap_paths(&refused, remap)
        });
        assert!(!upgraded);
        assert_eq!(Index::load(&data).folder(TREE).map(|f| f.documents), Some(true), "folder stays in document mode on error");
        assert!(mirror.exists(), "placeholders stay intact on error");
        assert_eq!(crate::shelf_space::ShelfSpace::load(&data).shelf, vec![old_gba]);
    }
}
