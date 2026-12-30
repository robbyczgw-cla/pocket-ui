//! Settings → Connections → Sync → **Library data**: the player's curation (favourites, play status, notes, ratings,
//! stickers, hidden games, smart shelves and play history) the same on every Pocket they own, through one more
//! Syncthing folder. The layout and the rules are in docs/SYNC-CURATION.md; in short:
//!
//! * **One folder per device.** `<data>/library-sync/<device>/` holds `library.json` and `history.json`, written only
//!   by that device (`<device>` is the start of its Syncthing device ID, [`device_folder`]). Syncthing replaces whole
//!   files, so two devices never write the same file and nothing one of them wrote is lost to a whole-file copy.
//! * **Every value carries its time.** A device's `library.json` is its whole knowledge: per game (keyed by system
//!   folder and file name, [`game_key`], never by the absolute path) and per field the value, when it was set and by
//!   whom ([`Reg`]). A removal is a value too (`null`, a tombstone), so "unstarred" beats an older "starred".
//! * **Merging on read.** A pass ([`pass`]) takes this device's files as they are now, stamps what changed since its
//!   own `library.json` with the time the file was written, then takes, field by field, the newest value of all
//!   devices (last writer wins; the device folder breaks a tie). What differs from this device's files comes back as
//!   [`Change`]s, which the App applies on the UI thread like any other edit ([`apply`]); only after that is the own
//!   `library.json` written ([`store`]), so a pass that never got applied is simply done again.
//! * **The own `library.json` says only what this device's files hold.** What it says and a file lacks is a removal to the next
//!   pass, on every device. So [`store`] reads the files once more, and what a card that refused a write does not have is not
//!   written down as if it had.
//! * **Smart shelves with exclusions are versions, not fields** ([`State::lenses`], `curator::store`). pocket-ui 1.0 skips that part
//!   of the file, so it can't lose them. Merging is a union without what a player removed, whatever the clocks say.
//! * **A shelf of `curator.json` is removed only by the player's word** (`CuratorStore::dropped`), and that word is just younger than
//!   the version it is about ([`stamp`]). When one device replaced a shelf's filters without having seen the ones here, these stay
//!   as a shelf of their own ([`rescues`]).
//! * **Play history is a union.** `history.json` holds every session and status change the device knows (its own play
//!   log's and the other devices'), de-duplicated by game and start. The other devices' sessions are shown with the
//!   own log (`play_log::set_extra`), never written into this device's play log.
//! * **A damaged file removes nothing.** What a missing or unreadable `library.json`, `favorites.json` or `curator.json`
//!   lacks is no removal ([`Partial`], `list_guard`): it comes back from the own folder and the other devices.
//! * **Nothing foreign can break the local data.** A file that is missing, cut off, damaged or from a newer version is
//!   skipped (and said in the log); fields this version doesn't know are carried along untouched.
//!
//! Every function here reads or writes files except the pure merge helpers: run them on a thread.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::case_stickers::CaseStickers;
use crate::curator::prefs::{Prefs as CuratorPrefs, SmartShelf};
use crate::favorites::Favorites;
use crate::curator::prefs::SHELF_NAME_MAX;
use crate::curator::store::{self, Lenses, Version};
use crate::library_meta::{GameMeta, LibraryMeta, Status, Sticker, RATING_MAX};
use crate::list_guard::{self, Reading, Replaced};
use crate::play_log::{self, Log};

/// The Syncthing folder below the data directory (Settings → Sync's "Pocket library data").
pub const FOLDER: &str = crate::list_guard::SYNC_FOLDER;
/// A device's curation, field by field with times.
pub const STATE_FILE: &str = "library.json";
/// A device's play history: every session it knows.
pub const HISTORY_FILE: &str = "history.json";
/// This device's own notes and favourites, in the data directory.
const LIBRARY_FILE: &str = "library.json";
const FAVORITES_FILE: &str = "favorites.json";
/// The values the App is given to apply, with their times, until the own folder has them ([`Pending`]). In no backup.
const PENDING_FILE: &str = "library-sync-pending.json";
/// The version written now.
pub const VERSION: u32 = 1;
/// After the device in a shelf's filters: set by a version that notes what it replaced ([`rescues`]).
const NOTES_REPLACED: char = '+';
/// A file from another device larger than this is not read (it is no file of ours).
pub const MAX_FILE: u64 = 64 << 20;

// ---- keys -------------------------------------------------------------------------------------------------------

/// The key of a game on every device: its system folder and file name, `gba/Pokemon Emerald (USA).gba`. Below
/// `/storage/roms` the system is the first folder (a game in a subfolder keeps its system); elsewhere the folder the
/// file is in. None for a path without a file name.
pub fn game_key(path: &Path) -> Option<String> {
    let name = path.file_name()?.to_str()?;
    let system = match path.strip_prefix(crate::sync::ROMS_DIR) {
        Ok(rel) => {
            let mut parts = rel.components();
            let first = parts.next()?.as_os_str().to_str()?;
            // A file right in /storage/roms has no system folder.
            parts.next()?;
            first
        }
        Err(_) => path.parent()?.file_name()?.to_str()?,
    };
    Some(format!("{system}/{name}"))
}

/// The folder of a device below [`FOLDER`]: the first two groups of its Syncthing device ID (`P7T4NX2-24CSKCT`), unique
/// enough among one person's devices and readable in a file manager. None for an ID that isn't one.
pub fn device_folder(device_id: &str) -> Option<String> {
    let groups: Vec<&str> = device_id.split('-').take(2).collect();
    let ok = groups.len() == 2 && groups.iter().all(|g| g.len() == 7 && g.bytes().all(|b| b.is_ascii_alphanumeric()));
    ok.then(|| groups.join("-"))
}

// ---- the files ----------------------------------------------------------------------------------------------------

/// A value with when it was set (Unix milliseconds) and by which device. `null` is "removed".
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Reg {
    #[serde(default)]
    pub v: Value,
    pub t: u64,
    pub d: String,
}

impl Reg {
    /// Whether `self` wins over `other`: newer, then the larger device folder, then the larger value (two devices
    /// never write the same field at the same millisecond with the same folder, but the order must be total).
    fn beats(&self, other: &Reg) -> bool {
        (self.t, &self.d, self.v.to_string()) > (other.t, &other.d, other.v.to_string())
    }
}

/// What a device knew about a game, a sticker or a shelf, unstamped: for showing and for finding the game. The
/// game's path is the one on the device that wrote it.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Info {
    #[serde(skip_serializing_if = "String::is_empty")]
    pub name: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub system: String,
    #[serde(skip_serializing_if = "String::is_empty")]
    pub path: String,
}

impl Info {
    pub fn is_empty(&self) -> bool {
        self.name.is_empty() && self.system.is_empty() && self.path.is_empty()
    }

    /// Fills what `self` lacks from `other`.
    fn fill(&mut self, other: &Info) {
        for (mine, theirs) in [(&mut self.name, &other.name), (&mut self.system, &other.system), (&mut self.path, &other.path)] {
            if mine.is_empty() {
                mine.clone_from(theirs);
            }
        }
    }
}

/// A game, sticker or shelf: its info and its fields.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Rec {
    #[serde(default, skip_serializing_if = "Info::is_empty")]
    pub info: Info,
    #[serde(default)]
    pub f: BTreeMap<String, Reg>,
}

/// A device's `library.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct State {
    pub version: u32,
    /// The device folder that wrote it.
    #[serde(default)]
    pub device: String,
    /// Games by [`game_key`]: `favorite`, `status`, `note`, `rating`, `hidden`, `case`, `sticker:<name>`.
    #[serde(default)]
    pub games: BTreeMap<String, Rec>,
    /// The player's stickers by name in lower case: `name`, `pinned`.
    #[serde(default)]
    pub stickers: BTreeMap<String, Rec>,
    /// Smart shelves by name in lower case: `lens`, `pinned`, `order`.
    #[serde(default)]
    pub shelves: BTreeMap<String, Rec>,
    /// The smart shelves with exclusions, and what is gone of them and of the filters in `shelves` ([`mark`]).
    #[serde(default, deserialize_with = "Lenses::lenient", skip_serializing_if = "Lenses::is_empty")]
    pub lenses: Lenses,
    /// Which filters in `shelves` ([`mark`]) which devices with an older version had in their lists ([`Seen`]). Always written:
    /// an older version drops it, and that is how its file is told from one of this version.
    #[serde(default)]
    pub seen: Option<Seen>,
}

/// By the mark of the filters: the folders of the devices that had them.
pub type Seen = BTreeMap<String, BTreeSet<String>>;

/// In [`Seen`] in place of a folder: the filters had not been sent when an older version's took their place. A card that refuses the
/// shelf they become doesn't make them older for the next pass.
const NOBODY: &str = "-";

/// One session in `history.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct SessionRec {
    /// The game's [`game_key`].
    pub g: String,
    /// Unix seconds of the start.
    pub s: u64,
    #[serde(default)]
    pub tz: i32,
    #[serde(default)]
    pub secs: u64,
    /// Its end was recorded.
    #[serde(default)]
    pub e: bool,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub em: String,
    /// The stretches between sleeps: (unix start, seconds).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub p: Vec<(u64, u64)>,
}

/// One status change in `history.json`.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct StatusRec {
    pub g: String,
    pub at: u64,
    #[serde(default)]
    pub tz: i32,
    pub st: Status,
}

/// A device's `history.json`.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct History {
    pub version: u32,
    #[serde(default)]
    pub device: String,
    /// The games of the sessions: name and system (for a game not on this device) and the writer's path.
    #[serde(default)]
    pub games: BTreeMap<String, Info>,
    #[serde(default)]
    pub sessions: Vec<SessionRec>,
    #[serde(default)]
    pub statuses: Vec<StatusRec>,
}

// ---- this device's data as fields ---------------------------------------------------------------------------------

/// Fields that are set (not default); a field that isn't here is `null`.
pub type Fields = BTreeMap<String, Value>;

/// Where a record lives.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Space {
    Game,
    Sticker,
    Shelf,
    /// [`State::lenses`]: no fields with times, so only a [`Change`] can be in it.
    Lens,
}

/// A game as this device has it.
#[derive(Clone, Debug, PartialEq)]
pub struct Entry {
    pub path: PathBuf,
    pub info: Info,
    pub fields: Fields,
}

/// This device's curation, as fields.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Local {
    pub games: BTreeMap<String, Entry>,
    pub stickers: BTreeMap<String, Fields>,
    pub shelves: BTreeMap<String, Fields>,
    /// The shelves' names as the player wrote them, by key.
    pub shelf_names: BTreeMap<String, String>,
    /// Keys two of this device's games share (the same file name in two folders of one system), with those games: left out of sync.
    pub ambiguous: BTreeMap<String, BTreeSet<PathBuf>>,
    /// Those of them of which the card doesn't say whether the other game is there: nothing is changed in them until it does.
    unclear: BTreeSet<String>,
    pub lenses: Lenses,
    /// Keys of the shelves the player took out of `curator.json`.
    pub dropped: BTreeSet<String>,
    /// Keys of shelves the sync leaves alone until the player renames them: older versions could make two with one key, and names
    /// longer than another device takes.
    pub unshared: BTreeSet<String>,
}

const GAME_FIELDS: [&str; 6] = ["favorite", "status", "note", "rating", "hidden", "case"];
const STICKER_PREFIX: &str = "sticker:";

/// Whether this version knows a field: the others (a newer pocket-ui's) are carried along, never changed here.
fn known(space: Space, field: &str) -> bool {
    match space {
        Space::Game => GAME_FIELDS.contains(&field) || field.strip_prefix(STICKER_PREFIX).is_some_and(|s| !s.is_empty()),
        Space::Sticker => matches!(field, "name" | "pinned"),
        Space::Shelf => matches!(field, "lens" | "pinned" | "order"),
        Space::Lens => false,
    }
}

/// A sticker's or shelf's key (names are unique regardless of case).
pub use crate::curator::prefs::name_key;

fn status_value(s: Status) -> Value {
    serde_json::to_value(s).unwrap_or(Value::Null)
}

/// The fields of a game: what the card and the lists show of the player's choices.
pub fn game_fields(g: &GameMeta, favorite: bool, stickers: &[Sticker]) -> Fields {
    let mut f = Fields::new();
    if favorite {
        f.insert("favorite".into(), Value::Bool(true));
    }
    if g.status_set || g.status != Status::NotStarted {
        f.insert("status".into(), status_value(g.status));
    }
    if !g.note.is_empty() {
        f.insert("note".into(), Value::String(g.note.clone()));
    }
    if g.rating > 0 {
        f.insert("rating".into(), Value::from(g.rating));
    }
    if g.hidden {
        f.insert("hidden".into(), Value::Bool(true));
    }
    if !g.case.is_empty() {
        f.insert("case".into(), case_value(&g.case));
    }
    for id in &g.stickers {
        if let Some(s) = stickers.iter().find(|s| s.id == *id) {
            f.insert(format!("{STICKER_PREFIX}{}", name_key(&s.name)), Value::Bool(true));
        }
    }
    f
}

/// The stickers on a game's case as the sync file holds them (`case_stickers`): `{"completed": true, "goty": 1998}`.
fn case_value(c: &CaseStickers) -> Value {
    if c.is_empty() {
        Value::Null
    } else {
        serde_json::to_value(c).unwrap_or(Value::Null)
    }
}

fn sticker_fields(s: &Sticker) -> Fields {
    let mut f = Fields::new();
    f.insert("name".into(), Value::String(s.name.clone()));
    if s.pinned {
        f.insert("pinned".into(), Value::Bool(true));
    }
    f
}

fn shelf_fields(s: &SmartShelf) -> Fields {
    let mut f = Fields::new();
    f.insert("lens".into(), serde_json::to_value(&s.lens).unwrap_or(Value::Null));
    f.insert("pinned".into(), Value::Bool(s.pinned));
    if !s.order.is_name() {
        f.insert("order".into(), serde_json::to_value(s.order).unwrap_or(Value::Null));
    }
    f
}

/// A file name without its extension, for a game's name when nothing better is known.
fn stem(path: &Path) -> String {
    path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default()
}

impl Local {
    /// This device's curation from the App's own types (read from the files on a thread, or the App's own copies).
    pub fn of(meta: &LibraryMeta, favs: &Favorites, prefs: &CuratorPrefs) -> Local {
        let stickers = meta.stickers();
        let mut local = Local::default();
        let mut paths: BTreeMap<String, BTreeSet<PathBuf>> = BTreeMap::new();
        let games = meta.games();
        for p in games.keys().map(PathBuf::from).chain(favs.list.iter().map(|f| f.path.clone())) {
            if let Some(k) = game_key(&p) {
                paths.entry(k).or_default().insert(p);
            }
        }
        for (key, set) in paths {
            if set.len() > 1 {
                local.ambiguous.insert(key, set);
                continue;
            }
            let Some(path) = set.into_iter().next() else { continue };
            let g = games.get(path.to_string_lossy().as_ref()).cloned().unwrap_or_default();
            let fav = favs.list.iter().find(|f| f.path == path);
            let fields = game_fields(&g, fav.is_some(), stickers);
            if fields.is_empty() {
                continue;
            }
            let system = key.split('/').next().unwrap_or_default().to_string();
            let info = Info {
                name: fav.map_or_else(|| stem(&path), |f| f.name.clone()),
                system: fav.map_or(system, |f| f.system.clone()),
                path: path.to_string_lossy().into_owned(),
            };
            local.games.insert(key, Entry { path, info, fields });
        }
        for s in stickers {
            local.stickers.insert(name_key(&s.name), sticker_fields(s));
        }
        for s in prefs.shelves.iter().filter(|s| s.is_plain()) {
            let twin = local.shelves.insert(name_key(&s.name), shelf_fields(s)).is_some();
            if twin || s.name.chars().count() > SHELF_NAME_MAX {
                local.unshared.insert(name_key(&s.name));
            }
            local.shelf_names.insert(name_key(&s.name), s.name.clone());
        }
        local.lenses = prefs.store.lenses().clone();
        local.dropped = prefs.store.dropped().clone();
        local
    }

    /// For lists that may lack games: a game here with the key of another one, which `own` names by its whole path and which is on
    /// this device too, is not that one. They share the key, also while the lists have only one of them. Only a card that says the
    /// other one is gone settles it the other way: while it gives no answer, the own record stays that game's.
    fn set_apart(&mut self, own: &State) {
        for (key, rec) in &own.games {
            let named = Path::new(&rec.info.path);
            let another = match (self.games.get(key), self.ambiguous.get(key)) {
                (Some(e), _) => e.path != named,
                (None, Some(paths)) => !paths.contains(named),
                (None, None) => false,
            };
            if !another || game_key(named).as_ref() != Some(key) {
                continue;
            }
            match list_guard::there(named) {
                Ok(true) => {}
                Ok(false) => continue,
                Err(e) => {
                    eprintln!("library sync: {}: {e}; what the lists lack of it stays guarded", named.display());
                    self.unclear.insert(key.clone());
                }
            }
            let paths = self.ambiguous.entry(key.clone()).or_default();
            paths.extend(self.games.remove(key).map(|e| e.path));
            paths.insert(named.to_path_buf());
        }
    }

    fn value(&self, space: Space, key: &str, field: &str) -> Option<&Value> {
        let fields = match space {
            Space::Game => &self.games.get(key)?.fields,
            Space::Sticker => self.stickers.get(key)?,
            Space::Shelf => self.shelves.get(key)?,
            Space::Lens => return None,
        };
        fields.get(field)
    }

    fn space(&self, space: Space) -> BTreeMap<&str, &Fields> {
        match space {
            Space::Game => self.games.iter().map(|(k, e)| (k.as_str(), &e.fields)).collect(),
            Space::Sticker => self.stickers.iter().map(|(k, f)| (k.as_str(), f)).collect(),
            Space::Shelf => self.shelves.iter().map(|(k, f)| (k.as_str(), f)).collect(),
            Space::Lens => BTreeMap::new(),
        }
    }
}

/// A value as this device would hold it (None: this version can't hold it, and it is left alone): a rating above five
/// is five, a status or lens of a newer version is not taken, a shelf's lens drops what this version doesn't know.
fn normalize(space: Space, field: &str, v: &Value) -> Option<Value> {
    if v.is_null() {
        return Some(Value::Null);
    }
    match (space, field) {
        (Space::Game, "favorite" | "hidden") | (Space::Sticker, "pinned") => v.as_bool().map(|b| if b { Value::Bool(true) } else { Value::Null }),
        (Space::Game, f) if f.starts_with(STICKER_PREFIX) => v.as_bool().map(|b| if b { Value::Bool(true) } else { Value::Null }),
        (Space::Game, "status") => serde_json::from_value::<Status>(v.clone()).ok().map(status_value),
        (Space::Game, "note") => v.as_str().map(|s| {
            if s.is_empty() {
                Value::Null
            } else {
                Value::String(s.chars().take(crate::library_meta::NOTE_MAX).collect())
            }
        }),
        (Space::Game, "case") => serde_json::from_value::<CaseStickers>(v.clone()).ok().map(|c| case_value(&c)),
        (Space::Game, "rating") => v.as_u64().map(|r| if r == 0 { Value::Null } else { Value::from(r.min(RATING_MAX as u64)) }),
        (Space::Sticker, "name") => v.as_str().filter(|s| !s.trim().is_empty()).map(|s| Value::String(s.to_string())),
        (Space::Shelf, "lens") => serde_json::from_value::<crate::curator::lens::Lens>(v.clone())
            .ok()
            // Made by hand: nobody sends exclusions here, where older versions would drop them.
            .filter(|l| !l.excludes())
            .and_then(|l| serde_json::to_value(l).ok()),
        (Space::Shelf, "pinned") => v.as_bool().map(Value::Bool),
        (Space::Shelf, "order") => serde_json::from_value::<crate::curator::sort::Order>(v.clone()).ok().map(|o| {
            if o.is_name() {
                Value::Null
            } else {
                serde_json::to_value(o).unwrap_or(Value::Null)
            }
        }),
        _ => None,
    }
}

// ---- merging ------------------------------------------------------------------------------------------------------

fn space_of(state: &State, space: Space) -> &BTreeMap<String, Rec> {
    match space {
        Space::Game => &state.games,
        Space::Sticker => &state.stickers,
        Space::Shelf | Space::Lens => &state.shelves,
    }
}

fn space_mut(state: &mut State, space: Space) -> &mut BTreeMap<String, Rec> {
    match space {
        Space::Game => &mut state.games,
        Space::Sticker => &mut state.stickers,
        Space::Shelf | Space::Lens => &mut state.shelves,
    }
}

const SPACES: [Space; 3] = [Space::Game, Space::Sticker, Space::Shelf];

/// This device's three files: `library.json` (status, note, rating, hidden, stickers), `favorites.json`, and `curator.json` (the
/// smart shelves). `smart-shelves.json` goes with the last one, but what it lacks never says anything.
const LISTS: [&str; 3] = [LIBRARY_FILE, FAVORITES_FILE, crate::curator::prefs::FILE];

/// Which of [`LISTS`] holds a field.
fn list_of(space: Space, field: &str) -> usize {
    match (space, field) {
        (Space::Game, "favorite") => 1,
        (Space::Shelf | Space::Lens, _) => 2,
        _ => 0,
    }
}

/// This device's files as the card has them now.
struct Lists {
    meta: LibraryMeta,
    favs: Favorites,
    prefs: CuratorPrefs,
    /// The shelves are as a save left them. Else one is still going on, or failed and could not be taken back, and what the files
    /// say of them must not reach another device.
    settled: bool,
}

/// How often and after how long the shelves are read again while they are being saved.
const SAVING: (u32, std::time::Duration) = (40, std::time::Duration::from_millis(25));

impl Lists {
    fn read(data_dir: &Path) -> Lists {
        let (mut prefs, mut settled) = (None, false);
        for attempt in 0..SAVING.0 {
            if attempt > 0 {
                std::thread::sleep(SAVING.1);
            }
            let before = store::settled(data_dir);
            prefs = Some(CuratorPrefs::load(data_dir));
            settled = before.is_some() && before == store::settled(data_dir);
            if settled {
                break;
            }
        }
        Lists { meta: LibraryMeta::load(data_dir), favs: Favorites::load(data_dir), prefs: prefs.unwrap_or_default(), settled }
    }

    /// What they hold; `own` is what this device wrote down before, `partial` which of them may lack something.
    fn local(&self, own: &State, partial: &[bool; 3]) -> Local {
        let mut local = Local::of(&self.meta, &self.favs, &self.prefs);
        if partial.contains(&true) {
            local.set_apart(own);
        }
        local
    }

    /// Where `state` differs from these lists in the games that share a key, which [`changes`] leaves out. The key doesn't say
    /// which of them a value belongs to, the whole path in its record does. Without one of ours there, it may be any of them, and
    /// all have to hold it.
    fn shared(&self, local: &Local, state: &State) -> Vec<Change> {
        let mut out = Vec::new();
        for (key, paths) in &local.ambiguous {
            let Some(rec) = state.games.get(key) else { continue };
            let named = Path::new(&rec.info.path);
            let games: Vec<(&Path, Fields)> = paths
                .iter()
                .map(PathBuf::as_path)
                .filter(|p| *p == named || !paths.contains(named))
                .map(|p| (p, game_fields(&self.meta.get(p), self.favs.contains(p), self.meta.stickers())))
                .collect();
            for (field, reg) in rec.f.iter().filter(|(f, _)| known(Space::Game, f)) {
                let Some(to) = normalize(Space::Game, field, &reg.v) else { continue };
                let held = |f: &Fields| f.get(field).cloned().unwrap_or(Value::Null);
                if let Some((path, fields)) = games.iter().find(|(_, f)| held(f) != to) {
                    out.push(Change {
                        space: Space::Game,
                        key: key.clone(),
                        field: field.clone(),
                        from: held(fields),
                        to,
                        path: path.to_path_buf(),
                        info: rec.info.clone(),
                        sticker: sticker_name(state, field),
                    });
                }
            }
        }
        out
    }

    fn readings(&self) -> [Reading; 3] {
        [self.meta.reading(), self.favs.reading(), self.prefs.reading()]
    }
}

/// How old what is in one of [`LISTS`] is, and what its gaps mean (`list_guard`).
#[derive(Clone, Debug, Default)]
pub struct Age {
    /// When the file, or the last good copy read in its place, was written (Unix milliseconds): the time a change found in it is
    /// given.
    pub written: u64,
    /// The file may lack what the player never removed: missing, unreadable, read from the last good copy, or saved from such a
    /// start since. What it lacks is no removal and becomes no tombstone; it comes back from the own folder and the other devices.
    pub partial: bool,
    /// The last good copies the list began from, oldest first, with their times: what is still as it was there is that old.
    layers: Vec<(u64, Local, Vec<Replaced>)>,
    /// Of the last good copy that was read: what another device's newer value had replaced already.
    replaced: Vec<Replaced>,
    /// How old the oldest layer's values are (without a layer: any value) nobody knows.
    lost: bool,
    /// The card gave no answer about where the list came from or how old it is: nothing in it is taken for a change and nothing is changed in it.
    unknown: bool,
}

/// The [`Age`] of each of [`LISTS`].
pub type Ages = [Age; 3];

impl Age {
    /// For the file `list` in `data_dir`, read as `reading` says; no time is later than `now`. Call it after the file was read:
    /// whoever saves a partial list notes that first.
    fn read(data_dir: &Path, list: usize, reading: Reading, now: u64) -> Age {
        let file = data_dir.join(LISTS[list]);
        let origin = match list_guard::origin(&file, reading) {
            Ok(o) => o,
            Err(e) => {
                eprintln!("library sync: {}: {e}; left alone this time", file.display());
                return Age { partial: true, unknown: true, ..Age::default() };
            }
        };
        let (mut layers, mut lost) = (Vec::new(), origin.lost);
        for layer in &origin.layers {
            match layer_fields(list, &layer.list) {
                Some(l) => layers.push((layer.t.min(now), l, layer.replaced.clone())),
                // Not a list of ours: as good as a note that can't be read.
                None => (lost, layers) = (true, Vec::new()),
            }
        }
        Age { written: origin.written.min(now), partial: origin.partial, layers, replaced: origin.replaced, lost, unknown: false }
    }

    /// When the value `v` of a field got into the list, as far as that is known (0: nobody knows, so any other value wins).
    fn of(&self, space: Space, key: &str, field: &str, v: &Value) -> u64 {
        let old = |replaced: &[Replaced]| replaced.iter().any(|r| r.v == *v && r.at == place(space, key, field));
        if old(&self.replaced) {
            return 0;
        }
        let mut t = self.written;
        for (at, layer, replaced) in self.layers.iter().rev() {
            let ambiguous = space == Space::Game && layer.ambiguous.contains_key(key);
            if !ambiguous && layer.value(space, key, field) != Some(v) {
                return t;
            }
            if old(replaced) {
                return 0;
            }
            t = t.min(*at);
        }
        if self.lost {
            0
        } else {
            t
        }
    }
}

/// Where a value is, for [`Replaced`].
fn place(space: Space, key: &str, field: &str) -> [String; 3] {
    [format!("{space:?}"), key.to_string(), field.to_string()]
}

/// The fields of one of [`LISTS`] from the JSON of its last good copy.
fn layer_fields(list: usize, json: &Value) -> Option<Local> {
    let (mut meta, mut favs, mut prefs) = (LibraryMeta::default(), Favorites::default(), CuratorPrefs::default());
    match list {
        0 => meta = LibraryMeta::of_json(json)?,
        1 => favs = Favorites::of_json(json)?,
        _ => prefs = CuratorPrefs::deserialize(json).ok()?,
    }
    Some(Local::of(&meta, &favs, &prefs))
}

/// `own` with what changed on this device since it was written: every field whose value in `local` differs from the
/// one in `own` gets that value, stamped with the time its file was written and with `me`. A game whose every field
/// was cleared gets tombstones. Ambiguous games and fields this version doesn't know or can't hold are left as they are.
/// From a partial file ([`Age`]) only values count, with their own age, and only those newer than the one in `own`: a gap is no
/// removal, and an older copy's value no edit of today.
///
/// Shelves of `curator.json` have rules of their own, which older versions can follow without knowing them. One that is gone here
/// is a removal only when the player removed it ([`Local::dropped`]), and then one millisecond younger than the version it is about:
/// an edit nobody saw here wins, whenever it was made. An edit is two younger at least, so it wins over such a removal. And what
/// filters it replaces is noted ([`mark`]).
/// `pending`: values of other devices that are here already keep their time ([`Pending`]).
pub fn stamp(local: &Local, own: &State, ages: &Ages, me: &str, pending: &Pending) -> State {
    let mut out = own.clone();
    out.lenses.merge(&local.lenses);
    out.version = VERSION;
    out.device = me.to_string();
    for space in SPACES {
        let local_space = local.space(space);
        let keys: BTreeSet<String> = local_space.keys().map(|k| k.to_string()).chain(space_of(own, space).keys().cloned()).collect();
        for key in keys {
            if space == Space::Game && local.ambiguous.contains_key(&key) {
                continue;
            }
            let removed = space == Space::Shelf && !local_space.contains_key(key.as_str());
            if space == Space::Shelf && (local.unshared.contains(&key) || removed && !local.dropped.contains(&key) && !pending.has(space, &key)) {
                continue;
            }
            let empty = Fields::new();
            let lf = local_space.get(key.as_str()).copied().unwrap_or(&empty);
            let State { games, stickers, shelves, lenses, .. } = &mut out;
            let rec = match space {
                Space::Game => games,
                Space::Sticker => stickers,
                Space::Shelf | Space::Lens => shelves,
            };
            let rec = rec.entry(key.clone()).or_default();
            let fields: BTreeSet<String> = lf.keys().chain(rec.f.keys()).filter(|f| known(space, f)).cloned().collect();
            for field in fields {
                let lv = lf.get(&field).cloned().unwrap_or(Value::Null);
                let held = match rec.f.get(&field) {
                    // A value this version can't hold (a newer status) was never applied: it is no change of ours.
                    Some(r) => match normalize(space, &field, &r.v) {
                        Some(v) => v,
                        None => continue,
                    },
                    None => Value::Null,
                };
                if lv != held {
                    let age = &ages[list_of(space, &field)];
                    let old = rec.f.get(&field);
                    if let Some(reg) = pending.of(space, &key, &field, &lv).filter(|r| !age.unknown && old.is_none_or(|old| r.beats(old))) {
                        rec.f.insert(field, reg.clone());
                        continue;
                    }
                    let mut t = age.of(space, &key, &field, &lv);
                    if age.unknown || age.partial && (lv.is_null() || old.is_some_and(|r| r.t >= t)) {
                        continue;
                    }
                    let mut d = me.to_string();
                    if space == Space::Shelf {
                        if removed && !local.dropped.contains(&key) {
                            continue;
                        }
                        match old {
                            Some(old) if removed => t = old.t.saturating_add(1),
                            Some(old) if !age.partial && t == age.written => t = t.max(old.t.saturating_add(2)),
                            _ => {}
                        }
                        if field == "lens" {
                            d.push(NOTES_REPLACED);
                            // Not one that was rescued: that shelf is there now.
                            let replaced = old.filter(|old| !old.v.is_null()).map(|old| mark(&key, old));
                            lenses.gone.extend(replaced.filter(|m| !lenses.live.contains_key(m)));
                        }
                    }
                    rec.f.insert(field, Reg { v: lv, t, d });
                }
            }
            // This device's own info, else what was known.
            match (space, local.games.get(&key)) {
                (Space::Game, Some(e)) => {
                    let mut info = e.info.clone();
                    info.fill(&rec.info);
                    rec.info = info;
                }
                (Space::Sticker, _) => {
                    if let Some(name) = lf.get("name").and_then(Value::as_str) {
                        rec.info.name = name.to_string();
                    }
                }
                (Space::Shelf, _) => {
                    if let Some(name) = local.shelf_names.get(&key) {
                        rec.info.name.clone_from(name);
                    }
                }
                _ => {}
            }
            if rec.f.is_empty() && rec.info.is_empty() {
                space_mut(&mut out, space).remove(&key);
            }
        }
    }
    out
}

/// Which filters of a shelf a register holds: every device works out the same mark, as registers are passed on as they are.
fn mark(key: &str, reg: &Reg) -> String {
    store::mark_of_register([key, &reg.t.to_string(), &reg.d, &reg.v.to_string()])
}

/// Takes into `seen` what `theirs`, the file of device `d`, shows of the filters set by this version, if an older one wrote it: that
/// device had them in its lists then. The others say themselves what they saw ([`NOTES_REPLACED`]), and pass on what they know here.
fn note_seen(seen: &mut Seen, theirs: &State, d: &str) {
    if let Some(known) = &theirs.seen {
        for (id, devices) in known {
            seen.entry(id.clone()).or_default().extend(devices.iter().cloned());
        }
        return;
    }
    for (key, reg) in filters_noted(theirs) {
        seen.entry(mark(key, reg)).or_default().insert(d.to_string());
    }
}

/// The filters in `state` set by a version that notes what it replaces.
fn filters_noted(state: &State) -> impl Iterator<Item = (&String, &Reg)> {
    state.shelves.iter().filter_map(|(key, rec)| Some((key, rec.f.get("lens")?))).filter(|(_, reg)| !reg.v.is_null() && reg.d.ends_with(NOTES_REPLACED))
}

/// The filters of shelves here that `merged` replaces or removes without the device that did so having seen them: each becomes a
/// shelf of its own, the same one on every device.
///
/// A device of this version says what it saw. An older one doesn't, so the device that set the filters (`me`) looks after them:
/// * the other had them in its lists (`seen`): it meant them, and they are gone, for every device;
/// * this pass is the first to send them: nobody saw them, they stay;
/// * they were sent, and nobody noticed whether they arrived before the other one's change: they stay when it is a deletion, which
///   would lose them. When it is an edit the newer filters go, as ever.
fn rescues(local: &Local, own: &State, stamped: &State, merged: &mut State, seen: &mut Seen, me: &str) -> Vec<Change> {
    let mut out = Vec::new();
    let mut gone = Vec::new();
    for (key, fields) in local.shelves.iter().filter(|(key, _)| !local.unshared.contains(*key)) {
        let filters = |s: &State| s.shelves.get(key).and_then(|r| r.f.get("lens")).cloned();
        let (Some(ours), Some(theirs)) = (filters(stamped), filters(merged)) else { continue };
        let Some(to) = normalize(Space::Shelf, "lens", &theirs.v) else { continue };
        let id = mark(key, &ours);
        let here = fields.get("lens");
        if here == Some(&to) || here != normalize(Space::Shelf, "lens", &ours.v).as_ref() || merged.lenses.gone.contains(&id) || merged.lenses.live.contains_key(&id) {
            continue;
        }
        if !theirs.d.ends_with(NOTES_REPLACED) {
            if ours.d.strip_suffix(NOTES_REPLACED) != Some(me) {
                continue;
            }
            let had = |d: &str| seen.get(&id).is_some_and(|devices| devices.contains(d));
            if had(&theirs.d) {
                gone.push(id);
                continue;
            }
            let sent = own.shelves.get(key).and_then(|r| r.f.get("lens")) == Some(&ours);
            if sent && !had(NOBODY) && !to.is_null() {
                continue;
            }
            if !sent {
                seen.entry(id.clone()).or_default().insert(NOBODY.to_string());
            }
        }
        let Ok(lens) = serde_json::from_value(ours.v.clone()) else { continue };
        let shelf = SmartShelf {
            name: local.shelf_names.get(key).unwrap_or(key).clone(),
            lens,
            pinned: fields.get("pinned").and_then(Value::as_bool).unwrap_or(true),
            order: fields.get("order").and_then(|o| serde_json::from_value(o.clone()).ok()).unwrap_or_default(),
            tags: Vec::new(),
        };
        let mut rescued = Lenses::default();
        rescued.live.insert(id, Version::of(&shelf, None, vec![format!("={key}")]));
        out.push(Change::lenses(key, here.cloned().unwrap_or_default(), &rescued));
    }
    merged.lenses.gone.extend(gone);
    out
}

/// Values of other devices given to the App to apply. Should the power go after the lists were saved and before the own folder
/// was, they are in the lists with the time of that save: without this note they would pass for the player's own edits, newer
/// than what a third device has set since.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Pending(Vec<Given>);

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
struct Given {
    at: [String; 3],
    reg: Reg,
}

impl Pending {
    fn read(data_dir: &Path) -> Pending {
        crate::fsutil::read_json_or_backup(&data_dir.join(PENDING_FILE)).unwrap_or_default()
    }

    fn has(&self, space: Space, key: &str) -> bool {
        !self.0.is_empty() && self.0.iter().any(|g| g.at[..2] == place(space, key, "")[..2])
    }

    fn of(&self, space: Space, key: &str, field: &str, v: &Value) -> Option<&Reg> {
        if self.0.is_empty() {
            return None;
        }
        let at = place(space, key, field);
        self.0.iter().find(|g| g.at == at).map(|g| &g.reg).filter(|r| normalize(space, field, &r.v).as_ref() == Some(v))
    }

    /// Notes what `changes` bring of `merged`, beside what is noted already: that may be in the lists, and not in the own folder.
    fn give(mut self, data_dir: &Path, changes: &[Change], merged: &State) -> io::Result<()> {
        let before = self.clone();
        for c in changes.iter().filter(|c| c.space != Space::Lens) {
            let Some(reg) = space_of(merged, c.space).get(&c.key).and_then(|r| r.f.get(&c.field)) else { continue };
            let at = place(c.space, &c.key, &c.field);
            match self.0.iter_mut().find(|g| g.at == at) {
                Some(given) => given.reg = reg.clone(),
                None => self.0.push(Given { at, reg: reg.clone() }),
            }
        }
        if self == before { Ok(()) } else { crate::fsutil::write_atomic(&data_dir.join(PENDING_FILE), &serde_json::to_vec(&self)?) }
    }

    /// The own folder has them now.
    fn done(data_dir: &Path) {
        match std::fs::remove_file(data_dir.join(PENDING_FILE)) {
            Err(e) if e.kind() != io::ErrorKind::NotFound => eprintln!("library sync: {PENDING_FILE} stays: {e}"),
            _ => {}
        }
    }
}

/// Takes into `into`, field by field, every value of `other` that is newer.
pub fn merge(into: &mut State, other: &State) {
    into.lenses.merge(&other.lenses);
    for space in SPACES {
        let mine = space_mut(into, space);
        for (key, rec) in space_of(other, space) {
            let e = mine.entry(key.clone()).or_default();
            e.info.fill(&rec.info);
            for (field, reg) in &rec.f {
                match e.f.get(field) {
                    Some(cur) if !reg.beats(cur) => {}
                    _ => {
                        e.f.insert(field.clone(), reg.clone());
                    }
                }
            }
        }
    }
}

/// A value of this device to change because another device set a newer one.
#[derive(Clone, Debug, PartialEq)]
pub struct Change {
    pub space: Space,
    pub key: String,
    pub field: String,
    /// The value on this device when the pass read it (`null`: not set). Applied only while it still is.
    pub from: Value,
    pub to: Value,
    /// The game's file on this device (games only).
    pub path: PathBuf,
    pub info: Info,
    /// For a game's sticker: the sticker's name, to make it when this device has no sticker of that name.
    pub sticker: String,
}

impl Change {
    /// A smart shelf `name` of every game, new from another device (the test driver's `sync-shelf`).
    pub fn new_shelf(name: &str) -> Self {
        Change {
            space: Space::Shelf,
            key: name_key(name),
            field: "lens".into(),
            from: Value::Null,
            to: serde_json::to_value(crate::curator::lens::Lens::default()).unwrap_or(Value::Null),
            path: PathBuf::new(),
            info: Info { name: name.into(), ..Info::default() },
            sticker: String::new(),
        }
    }

    /// Shelves with exclusions to take in; with the `key` of a shelf of `curator.json`, only while that has the filters `from`.
    fn lenses(key: &str, from: Value, to: &Lenses) -> Self {
        Change {
            space: Space::Lens,
            key: key.to_string(),
            field: "lenses".into(),
            from,
            to: serde_json::to_value(to).unwrap_or_default(),
            path: PathBuf::new(),
            info: Info::default(),
            sticker: String::new(),
        }
    }
}

/// Finds a game's file on this device by its key: the path this device already uses for it, else the whole path in the record
/// (this device's own if it ever had the game, else the one of the device that wrote it) unless the card says it isn't there,
/// else a game of the library with that key (`find`, from the game list), else `/storage/roms/<key>` when that file exists,
/// else the record's path all the same. Two games can share a key, and only a whole path tells them apart.
fn resolve(key: &str, info: &Info, local: &Local, find: &dyn Fn(&str) -> Option<PathBuf>) -> PathBuf {
    if let Some(e) = local.games.get(key) {
        return e.path.clone();
    }
    let named = Path::new(&info.path);
    if game_key(named).as_deref() == Some(key) && list_guard::there(named).unwrap_or(true) {
        return named.to_path_buf();
    }
    if let Some(p) = find(key) {
        return p;
    }
    let guess = Path::new(crate::sync::ROMS_DIR).join(key);
    if list_guard::there(&guess).unwrap_or(false) || info.path.is_empty() {
        return guess;
    }
    named.to_path_buf()
}

/// For a game's field that is a sticker: the sticker's name as `state` has it; else nothing.
fn sticker_name(state: &State, field: &str) -> String {
    let Some(key) = field.strip_prefix(STICKER_PREFIX) else { return String::new() };
    state.stickers.get(key).map(|r| r.info.name.clone()).filter(|n| !n.is_empty()).unwrap_or_else(|| key.to_string())
}

/// Whether a record can become a shelf on a device without one of its key: it has filters, and its name, cut to what a name may
/// have, still has this key. Another would be a shelf of another key here, and its own would pass for removed.
fn makes_a_shelf(key: &str, rec: &Rec) -> bool {
    let name = if rec.info.name.is_empty() { key } else { rec.info.name.as_str() };
    rec.f.get("lens").is_some_and(|r| !r.v.is_null()) && name_key(&name.chars().take(SHELF_NAME_MAX).collect::<String>()) == key
}

/// What differs between this device and the merged state: the changes to apply here.
pub fn changes(local: &Local, merged: &State, find: &dyn Fn(&str) -> Option<PathBuf>) -> Vec<Change> {
    let mut out = Vec::new();
    for space in SPACES {
        let local_space = local.space(space);
        for (key, rec) in space_of(merged, space) {
            if space == Space::Game && local.ambiguous.contains_key(key) {
                continue;
            }
            if space == Space::Shelf && !local_space.contains_key(key.as_str()) && !makes_a_shelf(key, rec) || local.unshared.contains(key) && space == Space::Shelf {
                continue;
            }
            let empty = Fields::new();
            let lf = local_space.get(key.as_str()).copied().unwrap_or(&empty);
            for (field, reg) in rec.f.iter().filter(|(f, _)| known(space, f)) {
                let Some(to) = normalize(space, field, &reg.v) else { continue };
                let from = lf.get(field).cloned().unwrap_or(Value::Null);
                if from != to {
                    let path = if space == Space::Game {
                        resolve(key, &rec.info, local, find)
                    } else {
                        PathBuf::new()
                    };
                    out.push(Change {
                        space,
                        key: key.clone(),
                        field: field.clone(),
                        from,
                        to,
                        path,
                        info: rec.info.clone(),
                        sticker: sticker_name(merged, field),
                    });
                }
            }
        }
    }
    out
}

// ---- applying -----------------------------------------------------------------------------------------------------

/// What [`apply`] did, and what of it is on the card.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Applied {
    pub applied: usize,
    /// Changed on this device meanwhile: left as the player set it (the next pass sends it on).
    pub skipped: usize,
    /// Taken back, because the card refused the file: the next pass finds them again.
    pub refused: usize,
    pub library: bool,
    pub favorites: bool,
    pub shelves: bool,
    /// A game was hidden or shown: the lists are read again.
    pub hidden: bool,
}

/// Where the shelf of `curator.json` with this key is in the list.
fn plain_shelf(prefs: &CuratorPrefs, key: &str) -> Option<usize> {
    prefs.shelves.iter().position(|s| s.is_plain() && name_key(&s.name) == key)
}

/// The value a change's field has on this device now.
fn current(c: &Change, meta: &LibraryMeta, favs: &Favorites, prefs: &CuratorPrefs) -> Value {
    let f = match c.space {
        Space::Game => game_fields(&meta.get(&c.path), favs.contains(&c.path), meta.stickers()),
        Space::Sticker => meta
            .stickers()
            .iter()
            .find(|s| name_key(&s.name) == c.key)
            .map(sticker_fields)
            .unwrap_or_default(),
        Space::Shelf => plain_shelf(prefs, &c.key).map(|i| shelf_fields(&prefs.shelves[i])).unwrap_or_default(),
        // A union with whatever is here by now; a rescue only while its shelf is as the pass read it.
        Space::Lens if c.key.is_empty() => return c.from.clone(),
        Space::Lens => return plain_shelf(prefs, &c.key).and_then(|i| shelf_fields(&prefs.shelves[i]).remove("lens")).unwrap_or(Value::Null),
    };
    f.get(&c.field).cloned().unwrap_or(Value::Null)
}

/// A sticker by its key, made (with `name`, else the key) when there is none; its id.
fn sticker_id(meta: &mut LibraryMeta, key: &str, name: &str) -> u32 {
    if let Some(s) = meta.stickers().iter().find(|s| name_key(&s.name) == key) {
        return s.id;
    }
    let id = meta.stickers().iter().map(|s| s.id + 1).max().unwrap_or(1);
    let name = if name.trim().is_empty() { key } else { name };
    let name: String = name.chars().take(crate::library_meta::STICKER_MAX).collect();
    meta.stickers_mut().push(Sticker { id, name, pinned: false });
    id
}

/// Applies the changes of a pass to the App's copies and saves the files they are in, below `data_dir`. A change whose value is
/// no longer the one the pass read is skipped, but its file is saved when the App has the new value already: the card, which is
/// what the pass read, does not. A file the card refuses takes its changes back with it, so the App never shows as there what
/// is not on the card, and the next pass brings them again. Before a file is saved, the values it loses are noted: its last good
/// copy may keep them (`list_guard::Guard::before_synced_save`). A list that only a sync can save is saved also without a change
/// (`list_guard::waits_for_sync`).
pub fn apply(changes: &[Change], meta: &mut LibraryMeta, favs: &mut Favorites, prefs: &mut CuratorPrefs, data_dir: &Path) -> (Applied, io::Result<()>) {
    let lost = LISTS.map(|name| waits_for_sync(&data_dir.join(name)));
    let touched = |list: usize| lost[list] || changes.iter().any(|c| list_of(c.space, &c.field) == list);
    let (old_meta, old_favs, old_prefs) = (touched(0).then(|| meta.clone()), touched(1).then(|| favs.clone()), touched(2).then(|| (prefs.shelves.clone(), prefs.lens_row, prefs.store.clone())));
    let mut unsaved = lost;
    for c in changes.iter().filter(|c| current(c, meta, favs, prefs) == c.to) {
        unsaved[list_of(c.space, &c.field)] = true;
    }
    let (mut done, applied) = take(changes, meta, favs, prefs);
    let mut result = Ok(());
    // Whether list `i` is on the card now; if not, its changes count as refused.
    let mut on_card = |i: usize, saved: io::Result<()>| {
        let Err(e) = saved else { return true };
        done.applied -= applied[i];
        done.refused += applied[i];
        if result.is_ok() {
            result = Err(io::Error::new(e.kind(), format!("{}: {e}", LISTS[i])));
        }
        false
    };
    let replaced = |i: usize| -> Vec<Replaced> {
        let lost = changes.iter().filter(|c| c.space != Space::Lens && list_of(c.space, &c.field) == i && !c.from.is_null());
        lost.map(|c| Replaced { at: place(c.space, &c.key, &c.field), v: c.from.clone() }).collect()
    };
    let changed = [done.library, done.favorites, done.shelves];
    let save = |i: usize| changed[i] || unsaved[i];
    if save(0) && !on_card(0, meta.save_synced(replaced(0))) {
        if let Some(old) = old_meta {
            meta.put_back(old);
        }
        (done.library, done.hidden) = (false, false);
    }
    if save(1) && !on_card(1, favs.save_synced(replaced(1))) {
        if let Some(old) = old_favs {
            *favs = old;
        }
        done.favorites = false;
    }
    if save(2) {
        prefs.curator_stays();
    }
    if save(2) && !on_card(2, prefs.save_synced(data_dir, replaced(2))) {
        if let Some(old) = old_prefs {
            (prefs.shelves, prefs.lens_row, prefs.store) = old;
        }
        done.shelves = false;
    }
    (done, result)
}

/// Whether only a sync can save this list now; false as well when the card doesn't say.
fn waits_for_sync(file: &Path) -> bool {
    list_guard::waits_for_sync(file).unwrap_or(false)
}

/// [`apply`] without the card: what was done, and how many changes in each of [`LISTS`]. All changes are checked before the first
/// is applied, so a shelf made by one change takes its pin from the next. Sticker definitions go first, then shelves (those with
/// exclusions before the others) and games, then the stickers removed (only when no game holds one any more).
fn take(changes: &[Change], meta: &mut LibraryMeta, favs: &mut Favorites, prefs: &mut CuratorPrefs) -> (Applied, [usize; 3]) {
    let mut done = Applied::default();
    let mut lists = [0; 3];
    let order = |c: &Change| match (c.space, c.to.is_null()) {
        (Space::Sticker, false) => 0,
        (Space::Lens, _) => 1,
        (Space::Shelf, _) => 2,
        (Space::Game, _) => 3,
        (Space::Sticker, true) => 4,
    };
    let mut valid: Vec<&Change> = changes.iter().filter(|c| current(c, meta, favs, prefs) == c.from).collect();
    done.skipped = changes.len() - valid.len();
    valid.sort_by_key(|c| order(c));
    for c in valid {
        let ok = match c.space {
            Space::Game => apply_game(c, meta, favs, &mut done),
            Space::Sticker => apply_sticker(c, meta, &mut done),
            Space::Shelf => apply_shelf(c, prefs, &mut done),
            Space::Lens => match Lenses::deserialize(&c.to) {
                Ok(theirs) => {
                    prefs.take_lenses(&theirs);
                    done.shelves = true;
                    true
                }
                Err(_) => false,
            },
        };
        if ok {
            done.applied += 1;
            lists[list_of(c.space, &c.field)] += 1;
        }
    }
    (done, lists)
}

fn apply_game(c: &Change, meta: &mut LibraryMeta, favs: &mut Favorites, done: &mut Applied) -> bool {
    let to = &c.to;
    if let Some(sticker) = c.field.strip_prefix(STICKER_PREFIX) {
        let on = to.as_bool() == Some(true);
        let id = match meta.stickers().iter().find(|s| name_key(&s.name) == sticker) {
            Some(s) => s.id,
            None if on => sticker_id(meta, sticker, &c.sticker),
            None => return true,
        };
        let g = meta.game_mut(&c.path);
        g.stickers.retain(|s| *s != id);
        if on {
            g.stickers.push(id);
        }
        done.library = true;
        return true;
    }
    match c.field.as_str() {
        "favorite" => {
            let system = if c.info.system.is_empty() {
                c.key.split('/').next().unwrap_or_default().to_string()
            } else {
                c.info.system.clone()
            };
            let name = if c.info.name.is_empty() { stem(&c.path) } else { c.info.name.clone() };
            done.favorites |= favs.set(&system, &name, &c.path, to.as_bool() == Some(true));
        }
        "status" => {
            let g = meta.game_mut(&c.path);
            match serde_json::from_value::<Status>(to.clone()) {
                Ok(s) => {
                    g.status = s;
                    g.status_set = true;
                }
                Err(_) => {
                    g.status = Status::NotStarted;
                    g.status_set = false;
                }
            }
            done.library = true;
        }
        "note" => {
            meta.game_mut(&c.path).note = to.as_str().unwrap_or_default().to_string();
            done.library = true;
        }
        "rating" => {
            meta.game_mut(&c.path).rating = to.as_u64().unwrap_or(0).min(RATING_MAX as u64) as u8;
            done.library = true;
        }
        "case" => {
            meta.game_mut(&c.path).case = serde_json::from_value::<CaseStickers>(to.clone()).unwrap_or_default();
            done.library = true;
        }
        "hidden" => {
            meta.game_mut(&c.path).hidden = to.as_bool() == Some(true);
            done.library = true;
            done.hidden = true;
        }
        _ => return false,
    }
    true
}

fn apply_sticker(c: &Change, meta: &mut LibraryMeta, done: &mut Applied) -> bool {
    match (c.field.as_str(), c.to.as_str(), c.to.as_bool()) {
        ("name", Some(name), _) => {
            let id = sticker_id(meta, &c.key, name);
            if let Some(s) = meta.stickers_mut().iter_mut().find(|s| s.id == id) {
                s.name = name.chars().take(crate::library_meta::STICKER_MAX).collect();
            }
        }
        ("name", None, _) => {
            // Removed on another device: gone here too, unless a game still holds it (put on later elsewhere).
            let Some(id) = meta.stickers().iter().find(|s| name_key(&s.name) == c.key).map(|s| s.id) else {
                return true;
            };
            if meta.games().values().any(|g| g.stickers.contains(&id)) {
                return false;
            }
            meta.stickers_mut().retain(|s| s.id != id);
            for g in meta.games_mut() {
                g.stickers.retain(|s| *s != id);
            }
        }
        ("pinned", _, on) => {
            let exists = meta.stickers().iter().any(|s| name_key(&s.name) == c.key);
            if !exists && on != Some(true) {
                return true;
            }
            let name = c.info.name.clone();
            let id = sticker_id(meta, &c.key, &name);
            if let Some(s) = meta.stickers_mut().iter_mut().find(|s| s.id == id) {
                s.pinned = on == Some(true);
            }
        }
        _ => return false,
    }
    done.library = true;
    true
}

fn apply_shelf(c: &Change, prefs: &mut CuratorPrefs, done: &mut Applied) -> bool {
    let at = plain_shelf(prefs, &c.key);
    match (c.field.as_str(), at) {
        ("lens", _) if c.to.is_null() => {
            if let Some(i) = at {
                prefs.shelves.remove(i);
            }
        }
        ("lens", Some(i)) => match serde_json::from_value(c.to.clone()) {
            Ok(lens) => prefs.shelves[i].lens = lens,
            Err(_) => return false,
        },
        ("lens", None) => match serde_json::from_value(c.to.clone()) {
            Ok(lens) => {
                let name = if c.info.name.is_empty() { c.key.clone() } else { c.info.name.clone() };
                let name: String = name.chars().take(SHELF_NAME_MAX).collect();
                prefs.shelves.push(SmartShelf {
                    name,
                    lens,
                    pinned: true,
                    order: Default::default(),
                    tags: Vec::new(),
                });
            }
            Err(_) => return false,
        },
        ("pinned", Some(i)) => prefs.shelves[i].pinned = c.to.as_bool() != Some(false),
        ("order", Some(i)) => prefs.shelves[i].order = serde_json::from_value(c.to.clone()).unwrap_or_default(),
        // A shelf removed here: its pin and order went with it.
        ("pinned" | "order", None) => return true,
        _ => return false,
    }
    done.shelves = true;
    true
}

// ---- play history -------------------------------------------------------------------------------------------------

/// This device's play log as history records.
pub fn export(log: &Log) -> History {
    let mut h = History {
        version: VERSION,
        ..History::default()
    };
    let keys: Vec<Option<String>> = log.games.iter().map(|g| game_key(Path::new(&g.path))).collect();
    for (i, g) in log.games.iter().enumerate() {
        if let Some(k) = &keys[i] {
            h.games.entry(k.clone()).or_insert_with(|| Info {
                name: g.name.clone(),
                system: g.system.clone(),
                path: g.path.clone(),
            });
        }
    }
    for s in &log.sessions {
        let Some(Some(g)) = keys.get(s.game) else { continue };
        h.sessions.push(SessionRec {
            g: g.clone(),
            s: s.start,
            tz: s.tz,
            secs: s.secs,
            e: s.ended,
            em: s.emulator.clone(),
            p: s.parts.iter().map(|p| (p.at, p.secs)).collect(),
        });
    }
    for c in &log.statuses {
        let Some(Some(g)) = keys.get(c.game) else { continue };
        h.statuses.push(StatusRec {
            g: g.clone(),
            at: c.at,
            tz: c.tz,
            st: c.status,
        });
    }
    h
}

/// Takes `other`'s sessions and status changes into `into`, each once: a session is its game and start (of two
/// copies the one with its end, then the longer, is kept), a status change its game, time and status.
pub fn union(into: &mut History, other: &History) {
    for (k, info) in &other.games {
        into.games.entry(k.clone()).or_default().fill(info);
    }
    let mut at: HashMap<(String, u64), usize> = into.sessions.iter().enumerate().map(|(i, s)| ((s.g.clone(), s.s), i)).collect();
    for s in &other.sessions {
        match at.get(&(s.g.clone(), s.s)) {
            Some(&i) => {
                let cur = &into.sessions[i];
                if (s.e, s.secs) > (cur.e, cur.secs) {
                    into.sessions[i] = s.clone();
                }
            }
            None => {
                at.insert((s.g.clone(), s.s), into.sessions.len());
                into.sessions.push(s.clone());
            }
        }
    }
    let seen: BTreeSet<(String, u64, String)> = into.statuses.iter().map(|c| (c.g.clone(), c.at, format!("{:?}", c.st))).collect();
    let mut seen = seen;
    for c in &other.statuses {
        if seen.insert((c.g.clone(), c.at, format!("{:?}", c.st))) {
            into.statuses.push(c.clone());
        }
    }
    into.sessions.sort_by(|a, b| (a.s, &a.g).cmp(&(b.s, &b.g)));
    into.statuses.sort_by(|a, b| (a.at, &a.g).cmp(&(b.at, &b.g)));
}

/// The sessions of `merged` that this device's own log doesn't have, as `play_log::Extra`, each game at its path here.
pub fn extra(merged: &History, own: &Log, local: &Local, find: &dyn Fn(&str) -> Option<PathBuf>) -> play_log::Extra {
    let mine: BTreeSet<(String, u64)> = own
        .sessions
        .iter()
        .filter_map(|s| own.games.get(s.game).and_then(|g| game_key(Path::new(&g.path))).map(|k| (k, s.start)))
        .collect();
    let mine_status: BTreeSet<(String, u64)> = own
        .statuses
        .iter()
        .filter_map(|c| own.games.get(c.game).and_then(|g| game_key(Path::new(&g.path))).map(|k| (k, c.at)))
        .collect();
    let mut out = play_log::Extra::default();
    let mut index: HashMap<String, usize> = HashMap::new();
    let mut game = |key: &str, out: &mut play_log::Extra| -> usize {
        if let Some(&i) = index.get(key) {
            return i;
        }
        let info = merged.games.get(key).cloned().unwrap_or_default();
        let path = resolve(key, &info, local, find);
        let name = if info.name.is_empty() { stem(&path) } else { info.name.clone() };
        let system = if info.system.is_empty() {
            key.split('/').next().unwrap_or_default().to_string()
        } else {
            info.system.clone()
        };
        out.games.push(play_log::Game {
            path: path.to_string_lossy().into_owned(),
            name,
            system,
        });
        index.insert(key.to_string(), out.games.len() - 1);
        out.games.len() - 1
    };
    for s in merged.sessions.iter().filter(|s| !mine.contains(&(s.g.clone(), s.s))) {
        let g = game(&s.g, &mut out);
        out.sessions.push(play_log::Session {
            game: g,
            start: s.s,
            tz: s.tz,
            secs: s.secs,
            ended: s.e,
            emulator: s.em.clone(),
            parts: s.p.iter().map(|&(at, secs)| play_log::Part { at, secs }).collect(),
            id: 0,
            // Not in `history.json` (yet): another device's sessions read as fresh starts.
            continued: false,
        });
    }
    for c in merged.statuses.iter().filter(|c| !mine_status.contains(&(c.g.clone(), c.at))) {
        let g = game(&c.g, &mut out);
        out.statuses.push(play_log::StatusChange {
            game: g,
            at: c.at,
            tz: c.tz,
            status: c.st,
        });
    }
    out
}

// ---- a pass -------------------------------------------------------------------------------------------------------

/// What a pass needs.
pub struct Setup<'a> {
    pub data_dir: &'a Path,
    /// The Syncthing folder (`<data>/library-sync`).
    pub root: &'a Path,
    /// This device's folder in it ([`device_folder`]).
    pub me: &'a str,
    /// Unix milliseconds now.
    pub now: u64,
    /// This device's play log; None with Play history off (then no history is read or written).
    pub log: Option<Arc<Log>>,
    /// A game of the library by its key (from the game list), for a game this device has no notes on yet.
    pub find: &'a dyn Fn(&str) -> Option<PathBuf>,
}

/// What a pass found.
#[derive(Debug, Default)]
pub struct Outcome {
    /// Set by the caller: which pass this is, to write its files only once its changes are applied.
    pub number: u64,
    /// The merged state: this device's `library.json` once the changes are applied and on the card.
    pub state: State,
    /// The merged history (None with Play history off).
    pub history: Option<History>,
    /// What to change on this device.
    pub changes: Vec<Change>,
    /// The other devices' sessions to show with the own log.
    pub extra: Option<play_log::Extra>,
    /// The other devices' folders that were read.
    pub devices: Vec<String>,
    /// This device's own state with its changes, before the other devices' were taken in: what [`store`] writes for a field the
    /// card does not have as merged.
    pub stamped: State,
    /// Which of this device's lists may lack what the player never removed ([`Age::partial`]).
    pub partial: [bool; 3],
    /// Which of them the card didn't say enough about ([`Age::unknown`]): an edit in it may be left out, and no [`Change`] says so.
    /// [`store`] ends no guard of such a list, and another pass is due.
    pub unclear: [bool; 3],
    /// Files that could not be read (for the log; never shown as an error).
    pub problems: Vec<String>,
    /// `state` differs from the file on the card.
    pub state_changed: bool,
    pub history_changed: bool,
    /// Only a sync can save one of this device's lists now (`list_guard::waits_for_sync`).
    pub lost: bool,
}

impl Outcome {
    /// Whether there is anything for [`apply`]: changes, or a list that only a sync can save, also when nothing in it differs.
    pub fn to_apply(&self) -> bool {
        self.lost || !self.changes.is_empty()
    }
}

/// Reads a JSON file of another device: None (and why, in `problems`) when it is missing, too big or not ours.
fn read_foreign<T: serde::de::DeserializeOwned>(path: &Path, problems: &mut Vec<String>) -> Option<T> {
    let meta = match std::fs::metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
        Err(e) => {
            problems.push(format!("{}: {e}", path.display()));
            return None;
        }
    };
    if !meta.is_file() || meta.len() > MAX_FILE {
        problems.push(format!("{}: not a file of ours ({} bytes)", path.display(), meta.len()));
        return None;
    }
    match std::fs::read(path)
        .map_err(|e| e.to_string())
        .and_then(|b| serde_json::from_slice(&b).map_err(|e| e.to_string()))
    {
        Ok(v) => Some(v),
        Err(e) => {
            problems.push(format!("{}: {e}", path.display()));
            None
        }
    }
}

/// The other devices' folders in `root`, sorted (hidden ones such as Syncthing's `.stfolder` left out).
pub fn devices(root: &Path, me: &str) -> Vec<String> {
    let mut out: Vec<String> = std::fs::read_dir(root)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| e.file_name().into_string().ok())
        .filter(|n| !n.starts_with('.') && n != me)
        .collect();
    out.sort();
    out
}

/// One pass: this device's files as they are, the own folder's state, every other device's; the merged result and what
/// to change here. It only notes what it gives to apply ([`Pending`]); [`store`] writes the own folder once the changes are applied.
pub fn pass(s: &Setup) -> Outcome {
    let mut out = Outcome::default();
    let lists = Lists::read(s.data_dir);
    let readings = lists.readings();
    let mut ages: Ages = std::array::from_fn(|i| Age::read(s.data_dir, i, readings[i], s.now));
    if !lists.settled {
        out.problems.push(format!("{}: the smart shelves are being saved; left alone this time", s.data_dir.display()));
        ages[2] = Age { partial: true, unknown: true, ..Age::default() };
    }
    for (i, name) in LISTS.iter().enumerate() {
        if matches!(readings[i], Reading::Backup | Reading::Unreadable) {
            out.problems.push(format!("{}: damaged on this device; nothing it lacks is removed anywhere", s.data_dir.join(name).display()));
        }
        out.partial[i] = ages[i].partial;
        out.unclear[i] = ages[i].unknown;
    }
    let own_dir = s.root.join(s.me);
    let own: State = crate::fsutil::read_json_or_backup(&own_dir.join(STATE_FILE)).unwrap_or_default();
    let mut local = lists.local(&own, &out.partial);
    if !lists.settled {
        local.lenses = Lenses::default();
    }
    let pending = Pending::read(s.data_dir);
    out.stamped = stamp(&local, &own, &ages, s.me, &pending);
    let mut merged = out.stamped.clone();
    let own_history: Option<History> = s
        .log
        .as_ref()
        .map(|_| crate::fsutil::read_json_or_backup(&own_dir.join(HISTORY_FILE)).unwrap_or_default());
    let mut history = s.log.as_ref().map(|log| {
        let mut h = export(log);
        if let Some(before) = &own_history {
            union(&mut h, before);
        }
        h
    });
    let mut seen = own.seen.clone().unwrap_or_default();
    for d in devices(s.root, s.me) {
        let dir = s.root.join(&d);
        let mut read_any = false;
        if let Some(state) = read_foreign::<State>(&dir.join(STATE_FILE), &mut out.problems) {
            note_seen(&mut seen, &state, &d);
            merge(&mut merged, &state);
            read_any = true;
        }
        if let Some(h) = history.as_mut() {
            if let Some(theirs) = read_foreign::<History>(&dir.join(HISTORY_FILE), &mut out.problems) {
                union(h, &theirs);
                read_any = true;
            }
        }
        if read_any {
            out.devices.push(d);
        }
    }
    out.changes = changes(&local, &merged, s.find);
    out.changes.extend(lists.shared(&local, &merged).into_iter().filter(|c| comes_back(c, &out.partial) && !local.unclear.contains(&c.key)));
    out.changes.extend(rescues(&local, &own, &out.stamped, &mut merged, &mut seen, s.me));
    // Only of filters that still are somewhere here: those a card refuses to give up are decided on again.
    let current: BTreeSet<String> = [&merged, &out.stamped].into_iter().flat_map(filters_noted).map(|(key, reg)| mark(key, reg)).collect();
    seen.retain(|id, _| current.contains(id));
    merged.seen = Some(seen);
    // Also the marks this device just made itself: an older version on it would drop them from its folder.
    if merged.lenses.live != local.lenses.live || !merged.lenses.gone.is_subset(&local.lenses.gone) {
        out.changes.push(Change::lenses("", Value::Null, &merged.lenses));
    }
    out.changes.retain(|c| !ages[list_of(c.space, &c.field)].unknown);
    if let Err(e) = pending.give(s.data_dir, &out.changes, &merged) {
        // Without the note a power cut would make them this player's own edits, so they wait for the next pass.
        out.problems.push(format!("{PENDING_FILE}: {e}; nothing of the other devices is taken in this time"));
        for c in std::mem::take(&mut out.changes) {
            out.unclear[list_of(c.space, &c.field)] = true;
        }
    }
    out.lost = LISTS.iter().any(|name| waits_for_sync(&s.data_dir.join(name)));
    out.state_changed = merged != own;
    if let (Some(h), Some(log)) = (history.as_mut(), s.log.as_ref()) {
        h.version = VERSION;
        h.device = s.me.to_string();
        out.history_changed = own_history.as_ref() != Some(h);
        out.extra = Some(extra(h, log, &local, s.find));
    }
    out.state = merged;
    out.history = history;
    out
}

/// Of [`Lists::shared`]: what a partial list lacks comes back also for a game that shares its key, to the one with the record's
/// path, no other.
fn comes_back(c: &Change, partial: &[bool; 3]) -> bool {
    partial[list_of(c.space, &c.field)] && c.from.is_null() && c.path == Path::new(&c.info.path)
}

/// What `state` says and `lists`, read from the card, could hold but do not: changes not applied yet, or refused by the card. A
/// change that changes nothing here (a shelf's pin without the shelf) is none.
fn open_changes(lists: &Lists, local: &Local, state: &State) -> Vec<Change> {
    let mut open = changes(local, state, &|_| None);
    if !open.is_empty() {
        let (mut meta, mut favs, mut prefs) = (lists.meta.clone(), lists.favs.clone(), lists.prefs.clone());
        take(&open, &mut meta, &mut favs, &mut prefs);
        let after = Local::of(&meta, &favs, &prefs);
        open.retain(|c| after.value(c.space, &c.key, &c.field).unwrap_or(&Value::Null) != &c.from);
    }
    open
}

/// Writes the own folder: `library.json` and `history.json` when they changed (Syncthing then sends them on). Call it once the
/// changes of `out` were applied, whether or not the card took them: this device's files are read again, and a field they do
/// not hold as the pass merged it is written as this device had it before the merge, so its absence is never taken for a
/// removal. The same goes for games that share a key: what another device set for that key is not on this card. A partial list whose
/// file on the card is seen to hold everything, theirs too, is whole again. A last good copy that may be behind its list is
/// renewed. Returns how much is still open: changes, lists the pass could not tell the age of, and lists that only a sync can save.
/// Not 0: another pass is due.
pub fn store(data_dir: &Path, root: &Path, me: &str, out: &Outcome) -> io::Result<usize> {
    let dir = root.join(me);
    if let (true, Some(h)) = (out.history_changed, out.history.as_ref()) {
        crate::fsutil::write_json(&dir.join(HISTORY_FILE), h)?;
    }
    // The notes before the lists: one that is still the same afterwards belongs to the list that was read.
    let files = LISTS.map(|name| data_dir.join(name));
    let notes = std::array::from_fn::<_, 3, _>(|i| list_guard::note(&files[i]).ok().flatten().filter(|n| out.partial[i] || list_guard::only_copy(n)));
    if !out.state_changed && !out.partial.contains(&true) && !out.unclear.contains(&true) && notes.iter().all(Option::is_none) {
        Pending::done(data_dir);
        return Ok(0);
    }
    let lists = Lists::read(data_dir);
    if !lists.settled {
        return Ok(1);
    }
    let local = lists.local(&out.stamped, &out.partial);
    let open = open_changes(&lists, &local, &out.state);
    let mut lenses = out.state.lenses.clone();
    lenses.merge(&local.lenses);
    let lenses_open = usize::from(lenses.live != local.lenses.live || !lenses.gone.is_subset(&local.lenses.gone));
    let full = State { lenses, ..out.state.clone() };
    let shared = lists.shared(&local, &out.state);
    let missing = || open.iter().chain(&shared);
    if out.state_changed {
        let file = dir.join(STATE_FILE);
        if missing().next().is_none() {
            crate::fsutil::write_json(&file, &full)?;
        } else {
            let state = without(&full, missing(), &out.stamped);
            // Nothing for Syncthing to send while a card goes on refusing.
            if crate::fsutil::read_json_or_backup::<State>(&file).as_ref() != Some(&state) {
                crate::fsutil::write_json(&file, &state)?;
            }
        }
    }
    Pending::done(data_dir);
    let readings = lists.readings();
    let unclear = lenses_open + out.unclear.iter().filter(|u| **u).count() + files.iter().filter(|f| waits_for_sync(f)).count();
    let mut result = Ok(open.len() + shared.iter().filter(|c| comes_back(c, &out.partial)).count() + unclear);
    for (i, file) in files.iter().enumerate() {
        let Some(seen) = &notes[i] else { continue };
        let lacks = || out.partial[i] && missing().any(|c| list_of(c.space, &c.field) == i);
        if readings[i] == Reading::Good && !out.unclear[i] && !lacks() {
            // One list's trouble is not the others'.
            if let Err(e) = list_guard::whole_again(file, seen) {
                result = Err(io::Error::new(e.kind(), format!("{}: {e}", LISTS[i])));
            }
        }
    }
    result
}

/// `state` with the fields of `open` as they are in `before`.
fn without<'a>(state: &State, open: impl Iterator<Item = &'a Change>, before: &State) -> State {
    let mut out = state.clone();
    for c in open {
        let space = space_mut(&mut out, c.space);
        let old = space_of(before, c.space).get(&c.key);
        let Some(rec) = space.get_mut(&c.key) else { continue };
        match old.and_then(|r| r.f.get(&c.field)) {
            Some(reg) => rec.f.insert(c.field.clone(), reg.clone()),
            None => rec.f.remove(&c.field),
        };
        if rec.f.is_empty() && old.is_none() {
            space.remove(&c.key);
        }
    }
    out
}

/// A map of the library's games by key for [`Setup::find`]; a key two games share is left out.
pub fn index<'a>(paths: impl IntoIterator<Item = &'a Path>) -> HashMap<String, Option<PathBuf>> {
    let mut out: HashMap<String, Option<PathBuf>> = HashMap::new();
    for p in paths {
        if let Some(k) = game_key(p) {
            out.entry(k).and_modify(|e| *e = None).or_insert_with(|| Some(p.to_path_buf()));
        }
    }
    out
}

/// Whether passes run: Syncthing is switched on here and Library data is shared. Off, nothing in the folder is read or
/// written and the other devices' sessions are not shown.
pub fn wanted(prefs: &crate::sync::Prefs) -> bool {
    prefs.enabled && prefs.library
}

/// The Syncthing folder of a data directory.
pub fn root(data_dir: &Path) -> PathBuf {
    data_dir.join(FOLDER)
}

/// Unix milliseconds now.
pub fn now_ms() -> u64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_millis() as u64)
}

#[cfg(test)]
mod tests;
