//! The shelf's game list as the last scan found it, kept in `<data>/library-cache.json`, so that a start with a cold
//! page cache (every power-on) shows the shelf without first listing every ROM folder on the card (205 ms of the
//! Mini V2's 319 ms to the first frame, 332 games in 23 systems; docs/ARCHITECTURE.md, Start).
//!
//! * [`start`]: the list for the first frame: the cache when it belongs to this es_systems.cfg (path, sha256, len),
//!   and this cache format ([`VERSION`]), also from another version of pocket-ui (the rescan then rewrites it);
//!   otherwise the folders are read as before (`library::load`), which is also what a first boot does.
//! * [`rescan`]: after the first frame the folders are read again on a thread; only a list that differs from the
//!   one on screen is swapped in by the app. If only the cache key changes, the app adopts it without a redraw.
//! * [`write`] / [`store_soon`]: the file is replaced atomically (`fsutil::write_atomic`), never on the UI thread, in
//!   the order the lists were handed in.
//!
//! The lists are without the games the player hid (`library::load_shown`): the cache holds what the shelf shows, so a
//! rescan compares like with like, and a game hidden or shown again is a change like any other.
//!
//! A damaged, cut-off or foreign file is ignored (logged) and the folders are read. The first line is the [`Key`]
//! alone, so a stale cache is turned away without parsing the list. `POCKETUI_LIBRARY_CACHE=0` switches the cache
//! off (every start reads the folders before the first frame, as before 2026-10-24), for comparisons on the device.

use crate::library::{self, System};
use std::io::{self, BufRead};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Mutex;

/// The cache's file in the data dir.
pub const FILE: &str = "library-cache.json";
/// Per-folder scan stamp cache in the data dir (`dir_scan`), avoiding redundant `read_dir` walks
/// and `.cue`/`.m3u`/`.gdi` reads for unchanged system folders during rescans.
pub const DIR_CACHE_FILE: &str = "library-dir-cache.json";
const DIR_CACHE_VERSION: u32 = 1;
/// FAT32 stores modification times in 2-second steps: a folder modified within this window of
/// `scanned_at` is treated as unsettled and re-walked on the next check (same invariant as `dir_index`).
const DIR_COARSE_SECS: i64 = 2;
/// The cache format; a file of another version is read as missing. 2 (2026-10-24): names of the same game twice in a
/// system carry what tells them apart, versions are taken off names ("Pipes.v1.02"), and a disc whose track file is
/// missing is left out: a list of format 1 would show the old names until the rescan swapped them.
/// 3 (2026-10-27): a file name with no capital letter is cased for the shelf ("Libbet and the Magic Floor").
/// 4 (2026-11-26): a console sold under regional names is one shelf with its other folders as parts (`region_pairs`).
/// 5: the key fingerprints es_systems.cfg by SHA-256 and byte length instead of modification time.
pub const VERSION: u32 = 5;
/// `0` switches the cache off.
pub const ENV: &str = "POCKETUI_LIBRARY_CACHE";

/// What a cached list belongs to: when any of it differs, the list is not used.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Key {
    pub version: u32,
    /// pocket-ui's version: an update may read the folders differently.
    pub app: String,
    pub es_systems: String,
    #[serde(default)]
    pub sha256: String,
    pub len: u64,
}

impl Key {
    /// The key of `es_systems` as it is now; None when it can't be read (then there is nothing to cache either).
    pub fn now(es_systems: &Path) -> Option<Key> {
        let (sha256, len) = es_systems_fingerprint(es_systems)?;
        Some(Key {
            version: VERSION,
            app: crate::update::app_version().to_string(),
            es_systems: es_systems.to_string_lossy().into_owned(),
            sha256,
            len,
        })
    }
}

fn es_systems_fingerprint(path: &Path) -> Option<(String, u64)> {
    use sha2::{Digest, Sha256};
    use std::io::Read;
    let mut file = crate::background_io::open_regular_until(path, false, || false).ok()??;
    let mut hasher = Sha256::new();
    let mut buf = [0u8; 8192];
    let mut len = 0u64;
    loop {
        let n = file.read(&mut buf).ok()?;
        if n == 0 {
            break;
        }
        hasher.update(&buf[..n]);
        len = len.saturating_add(n as u64);
    }
    let sha256 = hasher.finalize().iter().map(|b| format!("{b:02x}")).collect();
    Some((sha256, len))
}

/// Whether the cache is used (`POCKETUI_LIBRARY_CACHE` is not `0`).
pub fn enabled() -> bool {
    std::env::var(ENV).map_or(true, |v| v.trim() != "0")
}

pub fn path(data_dir: &Path) -> PathBuf {
    data_dir.join(FILE)
}

/// The cached list if it belongs to `key`; Err says why not (no file, another key, damaged), for the log.
pub fn read(data_dir: &Path, key: &Key) -> Result<Vec<System>, String> {
    read_if(data_dir, key, |found| found == key).map(|(systems, _)| systems)
}

/// The cached list and the key it was written for, when `fits` takes that key.
fn read_if(data_dir: &Path, key: &Key, fits: impl Fn(&Key) -> bool) -> Result<(Vec<System>, Key), String> {
    let file = crate::background_io::open(path(data_dir)).map_err(|e| if e.kind() == io::ErrorKind::NotFound { "none yet".to_string() } else { e.to_string() })?;
    let mut r = io::BufReader::new(file);
    let mut first = String::new();
    r.read_line(&mut first).map_err(|e| e.to_string())?;
    let found: Key = serde_json::from_str(first.trim_end()).map_err(|e| format!("damaged ({e})"))?;
    if !fits(&found) {
        return Err(stale_reason(&found, key));
    }
    let mut systems: Vec<System> = serde_json::from_reader(r).map_err(|e| format!("damaged ({e})"))?;
    library::drop_media(&mut systems);
    library::learn_names(&systems);
    // The names chosen since the list was written (Settings → Look → Cozy extras).
    library::name_region_pairs(&mut systems);
    Ok((systems, found))
}

fn stale_reason(found: &Key, now: &Key) -> String {
    if found.version != now.version {
        format!("cache format {} (this version reads {})", found.version, now.version)
    } else if found.app != now.app {
        format!("written by version {}", found.app)
    } else if found.es_systems != now.es_systems {
        format!("for {}", found.es_systems)
    } else {
        "es_systems.cfg changed".to_string()
    }
}

/// Serializes the writes: per cache file, the number of the list written last; the newest list handed in is the one
/// that stays (`store_soon` and a rescan on two threads).
static WRITTEN: Mutex<Vec<(PathBuf, u64)>> = Mutex::new(Vec::new());
static SEQ: AtomicU64 = AtomicU64::new(0);

/// Replaces the cache with `systems` for `key`, atomically. Call off the UI thread (two `fsync`s on the card).
pub fn write(data_dir: &Path, key: &Key, systems: &[System]) -> io::Result<()> {
    write_numbered(data_dir, key, systems, SEQ.fetch_add(1, Ordering::SeqCst) + 1)
}

fn write_numbered(data_dir: &Path, key: &Key, systems: &[System], seq: u64) -> io::Result<()> {
    let mut bytes = serde_json::to_vec(key).map_err(io::Error::other)?;
    bytes.push(b'\n');
    serde_json::to_writer(&mut bytes, systems).map_err(io::Error::other)?;
    let file = path(data_dir);
    let mut written = WRITTEN.lock().unwrap_or_else(|e| e.into_inner());
    if written.iter().any(|(p, n)| *p == file && *n > seq) {
        // A newer list was written while this one waited.
        return Ok(());
    }
    crate::fsutil::write_atomic(&file, &bytes)?;
    written.retain(|(p, _)| *p != file);
    written.push((file, seq));
    drop(written);
    flush_dir_cache(data_dir);
    Ok(())
}

/// [`write`] on a thread of its own, for a list read on the UI thread (Add games, an upload). The key is taken now.
pub fn store_soon(data_dir: &Path, es_systems: &Path, systems: Vec<System>) {
    if !enabled() {
        return;
    }
    let seq = SEQ.fetch_add(1, Ordering::SeqCst) + 1;
    let (data_dir, key) = (data_dir.to_path_buf(), Key::now(es_systems));
    let _ = std::thread::Builder::new().name("library-cache".into()).spawn(move || {
        if let Some(key) = key {
            if let Err(e) = write_numbered(&data_dir, &key, &systems, seq) {
                eprintln!("library: cache not written: {e}");
            }
        }
    });
}

/// The list for the first frame.
#[derive(Debug)]
pub enum Start {
    /// From the cache, which belongs to `key`: the folders are read again after the first frame ([`rescan`]).
    Cached { systems: Vec<System>, key: Key },
    /// Read from the folders (no usable cache): the cache is written after the first frame, for `key`.
    Scanned { systems: Vec<System>, key: Option<Key> },
}

impl Start {
    pub fn systems(&self) -> &[System] {
        match self {
            Start::Cached { systems: s, .. } | Start::Scanned { systems: s, .. } => s,
        }
    }
}

/// The cache when it is good for `es_systems`, else the folders (`library::load`, the error as it gives it). Logs
/// why a cache was not used.
pub fn start(data_dir: &Path, es_systems: &Path) -> Result<Start, String> {
    if !enabled() {
        return library::load_shown(es_systems, data_dir).map(|systems| Start::Scanned { systems, key: None });
    }
    let key = Key::now(es_systems);
    if let Some(k) = &key {
        // Another pocket-ui's list is good for the first frame: reading a big card takes longer than an update's
        // watchdog waits. Its key goes along, so the rescan after that frame writes the list for this version.
        let fits = |found: &Key| Key { app: k.app.clone(), ..found.clone() } == *k;
        match read_if(data_dir, k, fits) {
            Ok((systems, key)) => {
                if key.app != k.app {
                    println!("library: showing the list of version {} until the folders are read again", key.app);
                }
                return Ok(Start::Cached { systems, key });
            }
            Err(why) => println!("library: cache not used: {why}"),
        }
    }
    library::load_shown(es_systems, data_dir).map(|systems| Start::Scanned { systems, key })
}

/// `start` without the cache: the folders as they are now, the list then written for the next start. Cartridge mode with a
/// games card in (`cartridge::fresh_list_at_start`): a card swapped while the Pocket was off must not start the game the
/// cache remembers.
pub fn start_fresh(data_dir: &Path, es_systems: &Path) -> Result<Start, String> {
    let key = enabled().then(|| Key::now(es_systems)).flatten();
    library::load_shown(es_systems, data_dir).map(|systems| Start::Scanned { systems, key })
}

/// What reading the folders again found.
#[derive(Debug, PartialEq)]
pub enum Rescan {
    /// The same list and no new cache key.
    Same,
    /// The same list was written with a new key.
    KeyChanged(Key),
    /// A different list (games added, removed or renamed): the cache holds it already, for `key`.
    Changed { systems: Vec<System>, key: Option<Key> },
    Failed(String),
}

/// Reads the folders again and compares with `shown`, the list on screen (which the cache holds, or held when
/// `cached_key` was current). Writes the cache only when something changed.
pub fn rescan(data_dir: &Path, es_systems: &Path, shown: &[System], cached_key: Option<&Key>) -> Rescan {
    let key = Key::now(es_systems);
    // The list went missing or unreadable while games are on screen (a card hiccup, a file mid-copy): the list on screen
    // stays rather than being swapped for the built-in one, which would empty the shelf. The next start says it.
    if !shown.is_empty() && library::system_list_status(es_systems).fallback.is_some() {
        return Rescan::Failed("the system list can't be read".into());
    }
    // A background rescan runs after the first frame: apply already-cached checksum names so comparing against
    // a cached shelf does not strip recognized cartridge titles and bounce the shelf twice.
    let fresh = match library::load_shown_with_known(es_systems, data_dir, true) {
        Ok(s) => s,
        Err(e) => return Rescan::Failed(e),
    };
    if crate::background_io::check().is_err() { return Rescan::Same; }
    let same = fresh == shown;
    if same && key.as_ref() == cached_key {
        if enabled() {
            flush_dir_cache(data_dir);
        }
        return Rescan::Same;
    }
    let written = key.filter(|k| {
        if !enabled() { return false; }
        match write(data_dir, k, &fresh) {
            Ok(()) => true,
            Err(e) => {
                eprintln!("library: cache not written: {e}");
                false
            }
        }
    });
    if same {
        written.map_or(Rescan::Same, Rescan::KeyChanged)
    } else {
        Rescan::Changed { systems: fresh, key: written }
    }
}

/// How many games of `new` were not in `old`, by file (Settings › Games › Game check offers to look at them).
pub fn games_added(old: &[System], new: &[System]) -> usize {
    let had: std::collections::HashSet<&std::path::Path> = old.iter().flat_map(|s| s.games.iter().map(|g| g.path.as_path())).collect();
    new.iter().flat_map(|s| s.games.iter()).filter(|g| !had.contains(g.path.as_path())).count()
}

/// "3 games added, 1 removed" between two lists, for the log.
pub fn difference(old: &[System], new: &[System]) -> String {
    use std::collections::HashSet;
    let paths = |l: &[System]| l.iter().flat_map(|s| s.games.iter().map(|g| g.path.clone())).collect::<HashSet<_>>();
    let (a, b) = (paths(old), paths(new));
    let (added, removed) = (b.difference(&a).count(), a.difference(&b).count());
    format!("{added} games added, {removed} removed, {} systems before, {} now", old.len(), new.len())
}

/// The message for a game whose file is gone (deleted or moved since the list was read); None while it is there.
pub fn missing_game(name: &str, path: &Path) -> Option<String> {
    if path.exists() || path.as_os_str().is_empty() {
        return None;
    }
    // BaseOS synthesizes a read-only Splore shelf entry without writing Splore.png onto FAT32.
    if crate::device::baseos_host() && crate::hostsys::is_installed_splore(path) {
        return None;
    }
    let file = path.file_name().map(|f| f.to_string_lossy().into_owned()).unwrap_or_else(|| path.display().to_string());
    Some(format!("{name} can't start: its file \"{file}\" is no longer there. The list of games is being read again."))
}

pub use crate::fsutil::is_empty_file;

/// What the player is told about a game whose file is empty (the start, the game's card); None for any other game.
pub fn empty_game(name: &str, path: &Path) -> Option<String> {
    // Official PICO-8 is installed: ROCKNIX's `start_pico8.sh` launches Splore for an empty trigger file
    // (`Splore.png`, `Splore.p8`, `zzzsplore.p8`), so 0 bytes is intentional.
    if crate::hostsys::is_installed_splore(path) {
        return None;
    }
    // ROCKNIX's "Splore" is no game but PICO-8's game browser, and the official PICO-8 program is not there (it is not
    // on the shelf, only a Recent entry, the search or a script can still ask for it).
    if crate::hostsys::in_pico8_dir(path) && crate::hostsys::not_a_game("pico-8", path) {
        return Some("Splore is PICO-8's game browser, not a game, and it needs the PICO-8 program from lexaloffle.com in roms/pico-8. Your own PICO-8 games work without it.".into());
    }
    is_empty_file(path).then(|| format!("{name} can't start: its file is empty (0 bytes), so the copy didn't finish. Copy the game to the card again."))
}

// ---- per-folder directory-mtime scan cache (P-11) -----------------------------------------------------

/// Filesystem identity and timestamps for one directory or watched sheet/config file.
#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct EntryStamp {
    pub exists: bool,
    pub dev: u64,
    pub ino: u64,
    pub len: u64,
    pub mtime: i64,
    pub mtime_ns: i64,
    pub ctime: i64,
    pub ctime_ns: i64,
}

impl EntryStamp {
    /// Reads metadata for `path`; `Some(missing)` on `NotFound`, `None` on permission/I/O/cancel errors.
    pub(crate) fn of(path: &Path) -> Option<Self> {
        match crate::background_io::metadata(path) {
            Ok(m) => {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    Some(Self {
                        exists: true,
                        dev: m.dev(),
                        ino: m.ino(),
                        len: m.len(),
                        mtime: m.mtime(),
                        mtime_ns: m.mtime_nsec(),
                        ctime: m.ctime(),
                        ctime_ns: m.ctime_nsec(),
                    })
                }
                #[cfg(not(unix))]
                {
                    let secs = m
                        .modified()
                        .ok()
                        .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                        .map_or(0, |d| d.as_secs() as i64);
                    Some(Self { exists: true, dev: 0, ino: 0, len: m.len(), mtime: secs, mtime_ns: 0, ctime: secs, ctime_ns: 0 })
                }
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => Some(Self {
                exists: false,
                dev: 0,
                ino: 0,
                len: 0,
                mtime: 0,
                mtime_ns: 0,
                ctime: 0,
                ctime_ns: 0,
            }),
            Err(_) => None,
        }
    }

    /// True when the entry cannot suffer a same-tick / FAT32 2-second racy write relative to `scanned_at`.
    fn is_settled(&self, scanned_at: (i64, i64)) -> bool {
        if !self.exists {
            return true;
        }
        (self.mtime.saturating_add(DIR_COARSE_SECS), self.mtime_ns) < scanned_at
            && (self.ctime.saturating_add(DIR_COARSE_SECS), self.ctime_ns) < scanned_at
    }
}

/// Complete invalidation fingerprint for one scanned ROM folder (root dir, 1st-level subdirs, and
/// any disc sheet / symlink / trigger files whose contents or presence affect `scan_for`).
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct DirTreeStamp {
    pub scanned_at_secs: i64,
    pub scanned_at_ns: i64,
    pub root: EntryStamp,
    pub subdirs: Vec<(String, EntryStamp)>,
    pub watched_files: Vec<(String, EntryStamp)>,
}

impl DirTreeStamp {
    pub(crate) fn now_unix() -> (i64, i64) {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| (d.as_secs() as i64, d.subsec_nanos() as i64))
            .unwrap_or((0, 0))
    }

    /// True only when the clock has not moved backwards, every recorded entry was settled by at
    /// least `DIR_COARSE_SECS` before `scanned_at`, and every live `stat()` matches identically.
    pub(crate) fn is_fresh(&self, dir: &Path, now: (i64, i64)) -> bool {
        if now < (self.scanned_at_secs, self.scanned_at_ns) || !self.is_settled() {
            return false;
        }
        EntryStamp::of(dir) == Some(self.root)
            && self.subdirs.iter().chain(&self.watched_files).all(|(rel, expected)| EntryStamp::of(&dir.join(rel)) == Some(*expected))
    }

    /// Every recorded entry was settled by at least `DIR_COARSE_SECS` before `scanned_at`.
    fn is_settled(&self) -> bool {
        let scanned = (self.scanned_at_secs, self.scanned_at_ns);
        self.root.is_settled(scanned) && self.subdirs.iter().chain(&self.watched_files).all(|(_, entry)| entry.is_settled(scanned))
    }

    /// The same folder as `other` recorded, settled or not alike: only the time of the scan differs.
    fn same_but_for_scan_time(&self, other: &Self) -> bool {
        (self.root, &self.subdirs, &self.watched_files) == (other.root, &other.subdirs, &other.watched_files)
            && self.is_settled() == other.is_settled()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
struct DirCacheKey {
    system: String,
    dir: PathBuf,
    exts: Vec<String>,
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct DirCacheEntry {
    stamp: DirTreeStamp,
    games: Vec<crate::library::Game>,
}

#[derive(serde::Serialize, serde::Deserialize)]
struct PersistedDirCache {
    version: u32,
    app: String,
    entries: Vec<(DirCacheKey, DirCacheEntry)>,
}

#[derive(Default)]
struct DirScanStore {
    entries: std::collections::HashMap<DirCacheKey, DirCacheEntry>,
    loaded_dirs: std::collections::HashSet<PathBuf>,
    dirty_dirs: std::collections::HashSet<PathBuf>,
    /// Which cache keys belong to each `data_dir` so flushes persist only that card's folders.
    dir_keys: std::collections::HashMap<PathBuf, std::collections::HashSet<DirCacheKey>>,
    /// `forget_dir_scans`: this process ends, a scan still under way writes nothing for the next one.
    forgotten: std::collections::HashSet<PathBuf>,
}

static DIR_SCAN_STORE: std::sync::OnceLock<Mutex<DirScanStore>> = std::sync::OnceLock::new();

fn dir_store() -> &'static Mutex<DirScanStore> {
    DIR_SCAN_STORE.get_or_init(|| Mutex::new(DirScanStore::default()))
}

fn dir_cache_key(system: &str, dir: &Path, exts: &[String]) -> DirCacheKey {
    let mut norm: Vec<String> = exts.to_vec();
    norm.sort();
    norm.dedup();
    DirCacheKey { system: system.to_string(), dir: dir.to_path_buf(), exts: norm }
}

fn ensure_dir_cache_loaded(store: &mut DirScanStore, data_dir: &Path) {
    if !store.loaded_dirs.insert(data_dir.to_path_buf()) {
        return;
    }
    let file = data_dir.join(DIR_CACHE_FILE);
    let Ok(f) = crate::background_io::open(&file) else { return };
    let Ok(parsed): Result<PersistedDirCache, _> = serde_json::from_reader(io::BufReader::new(f)) else { return };
    if parsed.version != DIR_CACHE_VERSION || parsed.app != crate::update::app_version() {
        return;
    }
    let bucket = store.dir_keys.entry(data_dir.to_path_buf()).or_default();
    for (k, v) in parsed.entries {
        if store.entries.len() >= 512 && !store.entries.contains_key(&k) {
            break;
        }
        bucket.insert(k.clone());
        store.entries.entry(k).or_insert(v);
    }
}

/// Looks up a cached raw folder scan; returns `Some(games)` only when the directory tree stamp is
/// settled and matches every directory, subfolder, and watched sheet file on disk.
pub(crate) fn lookup_dir_scan(data_dir: Option<&Path>, system: &str, dir: &Path, exts: &[String]) -> Option<Vec<crate::library::Game>> {
    if !enabled() {
        return None;
    }
    let key = dir_cache_key(system, dir, exts);
    let candidate = {
        let mut store = dir_store().lock().unwrap_or_else(|e| e.into_inner());
        if let Some(d) = data_dir {
            ensure_dir_cache_loaded(&mut store, d);
        }
        store.entries.get(&key).cloned()
    }?;
    let now = DirTreeStamp::now_unix();
    // An empty listing is never taken on trust: a folder listed before Android allowed reading it comes up empty, and
    // the permission leaves the folder's time as it was.
    if !candidate.games.is_empty() && candidate.stamp.is_fresh(dir, now) {
        Some(candidate.games)
    } else {
        None
    }
}

/// Records a freshly scanned folder's games and filesystem stamp in the in-memory scan cache.
pub(crate) fn store_dir_scan(
    data_dir: Option<&Path>,
    system: &str,
    dir: &Path,
    exts: &[String],
    stamp: DirTreeStamp,
    games: &[crate::library::Game],
) {
    if !enabled() {
        return;
    }
    let key = dir_cache_key(system, dir, exts);
    let mut store = dir_store().lock().unwrap_or_else(|e| e.into_inner());
    if store.entries.len() >= 512 && !store.entries.contains_key(&key) {
        store.entries.clear();
        store.dir_keys.clear();
    }
    // The card is written only for a change. An empty listing is never taken from the cache, so it matters only when it
    // takes games off the list; a folder whose time is ahead of the clock is never settled and is listed at every start.
    let to_write = match store.entries.get(&key) {
        Some(old) if games.is_empty() => !old.games.is_empty(),
        Some(old) => old.games != games || !old.stamp.same_but_for_scan_time(&stamp),
        None => !games.is_empty(),
    };
    store.entries.insert(key.clone(), DirCacheEntry { stamp, games: games.to_vec() });
    if let Some(d) = data_dir {
        store.loaded_dirs.insert(d.to_path_buf());
        store.dir_keys.entry(d.to_path_buf()).or_default().insert(key);
        if to_write {
            store.dirty_dirs.insert(d.to_path_buf());
        }
    }
}

/// Persists dirty directory scan stamps for `data_dir` atomically so cold boots skip unchanged folders.
pub(crate) fn flush_dir_cache(data_dir: &Path) {
    if !enabled() {
        return;
    }
    let payload = {
        let mut store = dir_store().lock().unwrap_or_else(|e| e.into_inner());
        if !store.dirty_dirs.remove(data_dir) || store.forgotten.contains(data_dir) {
            return;
        }
        let Some(keys) = store.dir_keys.get(data_dir) else { return };
        let entries: Vec<(DirCacheKey, DirCacheEntry)> = keys
            .iter()
            .filter_map(|k| store.entries.get(k).map(|v| (k.clone(), v.clone())))
            .collect();
        if entries.is_empty() {
            return;
        }
        PersistedDirCache {
            version: DIR_CACHE_VERSION,
            app: crate::update::app_version().to_string(),
            entries,
        }
    };
    if let Ok(bytes) = serde_json::to_vec(&payload) {
        if let Err(e) = crate::fsutil::write_atomic(&data_dir.join(DIR_CACHE_FILE), &bytes) {
            eprintln!("library: dir scan cache not written: {e}");
        }
    }
}

/// Restart pocket-ui, asked for by the player: the next start reads every game folder on the card itself instead of trusting
/// the folders' stamps. A folder's time can stay as it was when games came onto it (a computer's copy with its dates kept,
/// a clock that was off, FAT's two-second steps), and only a new look finds them. The list for the first frame stays
/// ([`start`]), so the restart is as quick as before and the rescan after it brings the games. Any other start keeps both.
pub fn forget_dir_scans(data_dir: &Path) {
    let mut store = dir_store().lock().unwrap_or_else(|e| e.into_inner());
    store.forgotten.insert(data_dir.to_path_buf());
    store.dirty_dirs.remove(data_dir);
    for key in store.dir_keys.remove(data_dir).unwrap_or_default() {
        store.entries.remove(&key);
    }
    match std::fs::remove_file(data_dir.join(DIR_CACHE_FILE)) {
        Ok(()) => println!("library: the next start reads every folder again"),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => eprintln!("library: dir scan cache not removed: {e}"),
    }
}

/// The scans of `dir` in memory, taken now. Called later, they are back as if made at that moment, with what they found
/// then: a folder whose time didn't move. What other tests did to the shared memory in between doesn't matter.
#[cfg(test)]
pub(crate) fn remember_as_unchanged(dir: &Path) -> impl FnOnce() {
    let store = dir_store().lock().unwrap_or_else(|e| e.into_inner());
    let kept: Vec<(DirCacheKey, DirCacheEntry)> = store.entries.iter().filter(|(k, _)| k.dir == dir).map(|(k, v)| (k.clone(), v.clone())).collect();
    let dir = dir.to_path_buf();
    move || {
        let mut store = dir_store().lock().unwrap_or_else(|e| e.into_inner());
        for (key, mut entry) in kept {
            entry.stamp.root = EntryStamp::of(&dir).unwrap();
            (entry.stamp.scanned_at_secs, entry.stamp.scanned_at_ns) = DirTreeStamp::now_unix();
            store.entries.insert(key, entry);
        }
    }
}

#[cfg(test)]
pub(crate) fn clear_dir_scan_memory() {
    let mut store = dir_store().lock().unwrap_or_else(|e| e.into_inner());
    store.entries.clear();
    store.loaded_dirs.clear();
    store.dirty_dirs.clear();
    store.dir_keys.clear();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::library::Game;
    use crate::testutil::TestDir;

    #[test]
    fn r36s_secondary_library_scan_keeps_the_previous_shelf_after_a_launch() {
        let f = Fixture::new("pause-read");
        let shown = crate::library::load_shown(&f.es(), &f.data()).unwrap();
        std::fs::write(f.dir.join("roms/gba/Third.gba"), b"x").unwrap();
        let rescan = || rescan(&f.data(), &f.es(), &shown, None);
        assert!(!matches!(crate::background_io::after_launch_request(rescan), Rescan::Changed { .. }));
        assert!(matches!(rescan(), Rescan::Changed { .. }));
    }

    #[test]
    fn an_empty_game_file_is_named_as_such_and_a_healthy_or_missing_one_is_not() {
        let dir = TestDir::new("libcache-empty");
        let (empty, full, gone) = (dir.join("Tetris.gb"), dir.join("Mario.gb"), dir.join("Nothing.gb"));
        std::fs::write(&empty, b"").unwrap();
        std::fs::write(&full, b"x").unwrap();
        let msg = empty_game("Tetris", &empty).unwrap();
        assert!(msg.contains("Tetris") && msg.contains("empty") && !msg.contains("BIOS"), "{msg}");
        assert_eq!(empty_game("Mario", &full), None);
        assert_eq!(empty_game("Nothing", &gone), None, "a missing file has its own message (missing_game)");
        assert_eq!(empty_game("Dir", &dir.join(".")), None, "a folder game is no empty file");
        let pico = dir.join("pico-8");
        let carts = pico.join("carts");
        std::fs::create_dir_all(&carts).unwrap();
        let splore_png = pico.join("Splore.png");
        let splore_p8 = pico.join("Splore.p8");
        let zzzsplore = pico.join("zzzsplore.p8");
        let nested_splore = carts.join("zzzsplore.p8");
        let broken_cart = pico.join("Celeste.p8");
        for f in [&splore_png, &splore_p8, &zzzsplore, &nested_splore, &broken_cart] {
            std::fs::write(f, b"").unwrap();
        }
        // Without official PICO-8, Splore triggers explain how to install PICO-8; a real empty cart still says 0 bytes.
        for (label, f) in [("Splore", &splore_png), ("Splore", &splore_p8), ("zzzsplore", &zzzsplore), ("zzzsplore", &nested_splore)] {
            let why = empty_game(label, f).unwrap();
            assert!(why.contains("PICO-8") && why.contains("lexaloffle") && !why.contains("0 bytes"), "{f:?}: {why}");
        }
        assert!(empty_game("Celeste", &broken_cart).unwrap().contains("0 bytes"));
        // With official PICO-8 installed in roms/pico-8/pico8_64, Splore triggers launch cleanly; real 0-byte carts still fail.
        std::fs::write(pico.join("pico8_64"), b"x").unwrap();
        for (label, f) in [("Splore", &splore_png), ("Splore", &splore_p8), ("zzzsplore", &zzzsplore), ("zzzsplore", &nested_splore)] {
            assert_eq!(empty_game(label, f), None, "with pico8_64 installed {f:?} launches Splore");
        }
        assert!(empty_game("Celeste", &broken_cart).unwrap().contains("0 bytes"), "a real empty cart still fails");
        // With official PICO-8 in roms/pico-8/aarch64/pico8_64 instead, Splore also launches cleanly.
        std::fs::remove_file(pico.join("pico8_64")).unwrap();
        std::fs::create_dir_all(pico.join("aarch64")).unwrap();
        std::fs::write(pico.join("aarch64/pico8_64"), b"x").unwrap();
        for (label, f) in [("Splore", &splore_png), ("Splore", &splore_p8), ("zzzsplore", &zzzsplore), ("zzzsplore", &nested_splore)] {
            assert_eq!(empty_game(label, f), None, "with aarch64/pico8_64 installed {f:?} launches Splore");
        }
        assert!(empty_game("Celeste", &broken_cart).unwrap().contains("0 bytes"), "a real empty cart still fails");
    }

    struct Fixture {
        dir: crate::testutil::TestDir,
    }

    impl Fixture {
        fn new(tag: &str) -> Fixture {
            let dir = TestDir::new(&format!("libcache-{tag}"));
            std::fs::create_dir_all(dir.join("roms/gba")).unwrap();
            std::fs::create_dir_all(dir.join("data")).unwrap();
            for g in ["Alpha.gba", "Beta.gba"] {
                std::fs::write(dir.join("roms/gba").join(g), b"x").unwrap();
            }
            std::fs::write(
                dir.join("es_systems.cfg"),
                format!(
                    "<systemList><system><name>gba</name><fullname>Game Boy Advance</fullname><path>{}</path><extension>.gba</extension>\
                     <emulators><emulator name=\"retroarch\"><cores><core default=\"true\">mgba</core></cores></emulator></emulators></system></systemList>",
                    dir.join("roms/gba").display()
                ),
            )
            .unwrap();
            Fixture { dir }
        }
        fn es(&self) -> PathBuf {
            self.dir.join("es_systems.cfg")
        }
        fn data(&self) -> PathBuf {
            self.dir.join("data")
        }
        fn names(systems: &[System]) -> Vec<String> {
            systems.iter().flat_map(|s| s.games.iter().map(|g| g.name.clone())).collect()
        }
    }


    /// Android lists a folder it doesn't allow reading as empty, and allowing it leaves the folder's time as it was.
    #[test]
    fn a_folder_listed_empty_is_read_again_though_its_time_did_not_move() {
        let dir = TestDir::new("libcache-listed-empty");
        let (gba, cfg, data) = (dir.join("gba"), dir.join("es_systems.cfg"), dir.join("data"));
        std::fs::create_dir_all(&gba).unwrap();
        std::fs::write(&cfg, format!("<systemList><system><name>gba</name><path>{}</path><extension>.gba</extension></system></systemList>", gba.display())).unwrap();
        assert!(crate::library::load_shown(&cfg, &data).unwrap().is_empty());
        std::fs::write(gba.join("Found.gba"), b"x").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2150)); // The folder settles.
        // The empty listing with the folder's stamp of now: to the cache, nothing has changed since.
        for (_, entry) in dir_store().lock().unwrap_or_else(|e| e.into_inner()).entries.iter_mut().filter(|(k, _)| k.dir == gba) {
            entry.stamp.root = EntryStamp::of(&gba).unwrap();
            (entry.stamp.scanned_at_secs, entry.stamp.scanned_at_ns) = DirTreeStamp::now_unix();
        }
        assert_eq!(crate::library::load_shown(&cfg, &data).unwrap().len(), 1);
    }

    /// Listing an empty folder writes nothing to the card; a listing that takes games off the kept one is written.
    #[test]
    fn an_empty_folder_is_listed_without_writing_the_cache() {
        let dir = TestDir::new("libcache-empty-unwritten");
        let (gba, cfg, data) = (dir.join("gba"), dir.join("es_systems.cfg"), dir.join("data"));
        std::fs::create_dir_all(&gba).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(&cfg, format!("<systemList><system><name>gba</name><path>{}</path><extension>.gba</extension></system></systemList>", gba.display())).unwrap();
        let file = data.join(DIR_CACHE_FILE);
        let listed = || {
            let systems = crate::library::load_shown(&cfg, &data).unwrap();
            flush_dir_cache(&data);
            systems.len()
        };
        assert_eq!(listed(), 0);
        assert!(!file.exists(), "nothing to keep");
        std::fs::write(gba.join("Found.gba"), b"x").unwrap();
        assert_eq!(listed(), 1);
        assert!(std::fs::read_to_string(&file).unwrap().contains("Found.gba"));
        std::fs::remove_file(gba.join("Found.gba")).unwrap();
        assert_eq!(listed(), 0);
        assert!(!std::fs::read_to_string(&file).unwrap().contains("Found.gba"));
    }

    /// A card written by a computer whose clock is ahead has folder times that never settle, so those folders are listed
    /// at every start. Finding them as before writes nothing.
    #[test]
    fn a_folder_that_never_settles_is_not_written_again_unless_it_changed() {
        let dir = TestDir::new("libcache-ahead-of-the-clock");
        let (gba, cfg, data) = (dir.join("gba"), dir.join("es_systems.cfg"), dir.join("data"));
        std::fs::create_dir_all(&gba).unwrap();
        std::fs::create_dir_all(&data).unwrap();
        std::fs::write(&cfg, format!("<systemList><system><name>gba</name><path>{}</path><extension>.gba</extension></system></systemList>", gba.display())).unwrap();
        std::fs::write(gba.join("Found.gba"), b"x").unwrap();
        let ahead = std::time::SystemTime::now() + std::time::Duration::from_secs(86_400);
        std::fs::File::open(&gba).unwrap().set_modified(ahead).unwrap();
        let file = data.join(DIR_CACHE_FILE);
        let listed = || {
            crate::library::reset_thread_dir_walks();
            crate::library::load_shown(&cfg, &data).unwrap();
            flush_dir_cache(&data);
            crate::library::thread_dir_walks()
        };
        assert_eq!(listed(), 1);
        std::fs::remove_file(&file).unwrap();
        assert_eq!(listed(), 1, "listed again");
        assert!(!file.exists(), "and found as before: nothing to write");
        std::fs::write(gba.join("Second.gba"), b"x").unwrap();
        std::fs::File::open(&gba).unwrap().set_modified(ahead).unwrap();
        assert_eq!(listed(), 1);
        assert!(std::fs::read_to_string(&file).unwrap().contains("Second.gba"));
    }

    #[test]
    fn a_scanned_list_comes_back_from_the_cache_unchanged() {
        let f = Fixture::new("roundtrip");
        let Ok(Start::Scanned { systems, key: Some(key) }) = start(&f.data(), &f.es()) else { panic!("no cache yet: read from the folders") };
        assert_eq!(Fixture::names(&systems), ["Alpha", "Beta"]);
        assert_eq!(systems[0].core.as_deref(), Some("mgba"));
        write(&f.data(), &key, &systems).unwrap();
        // The folders change; the cache still says what was there (that's the point: they aren't read).
        std::fs::remove_file(f.dir.join("roms/gba/Beta.gba")).unwrap();
        match start(&f.data(), &f.es()).unwrap() {
            Start::Cached { systems: cached, key: k } => {
                assert_eq!(cached, systems, "every field, emulators and paths included");
                assert_eq!(k, key);
            }
            other => panic!("expected the cache, got {other:?}"),
        }
        // The first line is the key alone.
        let text = std::fs::read_to_string(path(&f.data())).unwrap();
        let first: Key = serde_json::from_str(text.lines().next().unwrap()).unwrap();
        assert_eq!(first, key);
    }

    /// A list kept before films and music were Pocket Media's has them as games: the first frame must not show them, from
    /// this version's cache or an earlier one's, and reading the folders again finds nothing to change on the shelf.
    #[test]
    fn a_list_kept_with_films_as_games_comes_back_without_them() {
        let f = Fixture::new("films");
        let key = Key::now(&f.es()).unwrap();
        let clean = library::load(&f.es()).unwrap();
        let mut old = clean.clone();
        let film = |rel: &str| Game { path: f.dir.join("roms").join(rel), name: "A film".into(), ..clean[0].games[0].clone() };
        old[0].games.push(film("Videos/gba/x.gba"));
        for (name, rel) in [("mplayer", "elsewhere/x.mkv"), ("psx", "Videos/psx/Disc.cue"), ("snes", "music/y.sfc")] {
            old.push(System { name: name.into(), games: vec![film(rel)], ..clean[0].clone() });
        }
        // A console's own folder called Music is no music.
        let mut kept = clean.clone();
        for list in [&mut old, &mut kept] {
            list[0].games.push(film("gba/Music/Song Maker.gba"));
        }
        for app in [key.app.clone(), "0.0.1".to_string()] {
            write(&f.data(), &Key { app: app.clone(), ..key.clone() }, &old).unwrap();
            let Ok(Start::Cached { systems, .. }) = start(&f.data(), &f.es()) else { panic!("{app}: the kept list is good for the first frame") };
            assert_eq!(systems, kept, "{app}");
        }
    }

    #[test]
    fn a_changed_es_systems_or_cache_format_is_not_used() {
        let f = Fixture::new("invalid");
        let key = Key::now(&f.es()).unwrap();
        let systems = library::load(&f.es()).unwrap();
        for (what, other) in [
            ("format", Key { version: VERSION + 1, ..key.clone() }),
            ("size", Key { len: key.len + 1, ..key.clone() }),
            ("sha256", Key { sha256: "0".repeat(64), ..key.clone() }),
            ("another es_systems.cfg", Key { es_systems: "/elsewhere/es_systems.cfg".into(), ..key.clone() }),
        ] {
            write(&f.data(), &other, &systems).unwrap();
            assert!(read(&f.data(), &key).is_err(), "{what}");
            assert!(matches!(start(&f.data(), &f.es()), Ok(Start::Scanned { .. })), "{what}: the folders are read");
        }
        // es_systems.cfg rewritten (a different size): the cache of the old one is stale.
        write(&f.data(), &key, &systems).unwrap();
        assert!(read(&f.data(), &key).is_ok());
        let cfg = std::fs::read_to_string(f.es()).unwrap();
        std::fs::write(f.es(), format!("{cfg}\n")).unwrap();
        assert_eq!(read(&f.data(), &Key::now(&f.es()).unwrap()), Err("es_systems.cfg changed".into()));
    }

    #[test]
    fn same_es_systems_content_with_new_mtime_hits_cache_and_changed_content_misses() {
        let f = Fixture::new("content-key");
        let Ok(Start::Scanned { systems, key: Some(key) }) = start(&f.data(), &f.es()) else {
            panic!("first start reads from the folders");
        };
        write(&f.data(), &key, &systems).unwrap();

        // Rewrite with identical content and a different modification time: must stay a cache hit.
        let cfg = std::fs::read(f.es()).unwrap();
        let bumped = std::time::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
        let file = std::fs::OpenOptions::new().write(true).open(f.es()).unwrap();
        file.set_modified(bumped).unwrap();
        drop(file);
        match start(&f.data(), &f.es()).unwrap() {
            Start::Cached { systems: cached, .. } => assert_eq!(cached, systems),
            other => panic!("same es_systems.cfg content with new mtime must hit cache, got {other:?}"),
        }

        // Replace with different content of the exact same byte length and the exact same mtime: must miss.
        let mut changed = cfg.clone();
        let pos = changed.windows(b"Game Boy Advance".len()).position(|w| w == b"Game Boy Advance").unwrap();
        changed[pos..pos + b"Game Boy Advance".len()].copy_from_slice(b"Game Boy Changed");
        assert_eq!(changed.len(), cfg.len());
        std::fs::write(f.es(), &changed).unwrap();
        std::fs::OpenOptions::new().write(true).open(f.es()).unwrap().set_modified(bumped).unwrap();
        match start(&f.data(), &f.es()).unwrap() {
            Start::Scanned { .. } => {}
            other => panic!("changed es_systems.cfg content with same len and mtime must miss cache, got {other:?}"),
        }

        // Legacy version-4 cache JSON (with mtime/mtime_ns, no sha256) cleanly misses as an old format.
        let legacy = format!(
            "{{\"version\":4,\"app\":\"{}\",\"es_systems\":\"{}\",\"mtime\":1,\"mtime_ns\":2,\"len\":{}}}\n[]",
            crate::update::app_version(),
            f.es().display(),
            changed.len()
        );
        std::fs::write(path(&f.data()), legacy).unwrap();
        assert_eq!(read(&f.data(), &Key::now(&f.es()).unwrap()), Err("cache format 4 (this version reads 5)".into()));
    }

    #[test]
    fn r36s_fix_a_the_update_boot_uses_the_old_list_then_adopts_the_new_key_once() {
        let f = Fixture::new("update-key");
        let key = Key::now(&f.es()).unwrap();
        let old = Key { app: "0.0.0-old".into(), ..key.clone() };
        let systems = library::load_shown(&f.es(), &f.data()).unwrap();
        write(&f.data(), &old, &systems).unwrap();
        let Start::Cached { systems: shown, key: used } = start(&f.data(), &f.es()).unwrap() else {
            panic!("an update must show its first frame from the old cache");
        };
        assert_eq!(used, old);
        assert_eq!(shown, systems);
        let adopted = match rescan(&f.data(), &f.es(), &shown, Some(&used)) {
            Rescan::Same => panic!("an equal rescan must send the app its new cache key"),
            Rescan::Failed(error) => panic!("{error}"),
            Rescan::KeyChanged(key) => Some(key),
            Rescan::Changed { .. } => panic!("the visible library is unchanged"),
        };
        assert_eq!(adopted.as_ref(), Some(&key));
        assert_eq!(read(&f.data(), &key).unwrap(), systems);
        std::fs::File::open(path(&f.data())).unwrap().set_modified(std::time::SystemTime::UNIX_EPOCH).unwrap();
        assert_eq!(rescan(&f.data(), &f.es(), &shown, adopted.as_ref()), Rescan::Same);
        assert_eq!(std::fs::metadata(path(&f.data())).unwrap().modified().unwrap(), std::time::SystemTime::UNIX_EPOCH);
    }

    #[test]
    fn a_damaged_cache_is_ignored_and_the_folders_are_read() {
        let f = Fixture::new("corrupt");
        let key = Key::now(&f.es()).unwrap();
        let systems = library::load(&f.es()).unwrap();
        write(&f.data(), &key, &systems).unwrap();
        let good = std::fs::read(path(&f.data())).unwrap();
        for (what, bytes) in [
            ("empty", Vec::new()),
            ("cut off", good[..good.len() - 7].to_vec()),
            ("cut off in the key", good[..10].to_vec()),
            ("garbage", b"\x00\xffnot json at all".to_vec()),
            ("no list", [&good[..good.iter().position(|b| *b == b'\n').unwrap() + 1], b"{}"].concat()),
        ] {
            std::fs::write(path(&f.data()), &bytes).unwrap();
            assert!(read(&f.data(), &key).is_err(), "{what}");
            match start(&f.data(), &f.es()) {
                Ok(Start::Scanned { systems: s, .. }) => assert_eq!(s, systems, "{what}"),
                other => panic!("{what}: {other:?}"),
            }
        }
    }

    /// Hide on the card: every list is made from what `start` and `rescan` give, so the game is gone from the shelf,
    /// the search and Curator (both built from that list) and Favorites (resolved against it) at once, and back the
    /// same way. The cache holds the shown list, so a start from it shows what the shelf showed.
    #[test]
    fn a_hidden_game_is_left_out_of_the_start_the_rescan_the_cache_and_the_search() {
        let f = Fixture::new("hidden");
        let beta = f.dir.join("roms/gba/Beta.gba");
        let mut meta = crate::library_meta::LibraryMeta::load(&f.data());
        meta.set_hidden(&beta, true).unwrap();
        let Ok(Start::Scanned { systems, key: Some(key) }) = start(&f.data(), &f.es()) else { panic!("read from the folders") };
        assert_eq!(Fixture::names(&systems), ["Alpha"]);
        let games: Vec<(usize, usize, &str)> = systems.iter().enumerate().flat_map(|(s, sys)| sys.games.iter().enumerate().map(move |(g, x)| (s, g, x.name.as_str()))).collect();
        assert!(crate::search::Index::build(games).search("beta", &|_| true).is_empty(), "the search is made from the list");
        write(&f.data(), &key, &systems).unwrap();
        assert_eq!(rescan(&f.data(), &f.es(), &systems, Some(&key)), Rescan::Same, "a hidden game is no change by itself");
        meta.set_hidden(&beta, false).unwrap();
        let Rescan::Changed { systems: fresh, .. } = rescan(&f.data(), &f.es(), &systems, Some(&key)) else { panic!("shown again is a change") };
        assert_eq!(Fixture::names(&fresh), ["Alpha", "Beta"]);
        assert!(matches!(start(&f.data(), &f.es()), Ok(Start::Cached { systems, .. }) if Fixture::names(&systems) == ["Alpha", "Beta"]));
    }

    #[test]
    fn the_rescan_reports_and_writes_only_a_change() {
        let f = Fixture::new("rescan");
        let key = Key::now(&f.es()).unwrap();
        let shown = library::load(&f.es()).unwrap();
        // Equal: nothing is written (no cache file appears) and nothing comes back.
        assert_eq!(rescan(&f.data(), &f.es(), &shown, Some(&key)), Rescan::Same);
        assert!(!path(&f.data()).exists(), "an equal list writes nothing");
        write(&f.data(), &key, &shown).unwrap();
        let before = std::fs::metadata(path(&f.data())).unwrap().modified().unwrap();
        assert_eq!(rescan(&f.data(), &f.es(), &shown, Some(&key)), Rescan::Same);
        assert_eq!(std::fs::metadata(path(&f.data())).unwrap().modified().unwrap(), before);
        // A game added and one deleted: the new list, and the cache holds it.
        std::fs::write(f.dir.join("roms/gba/Gamma.gba"), b"x").unwrap();
        std::fs::remove_file(f.dir.join("roms/gba/Alpha.gba")).unwrap();
        let Rescan::Changed { systems: fresh, key: Some(k) } = rescan(&f.data(), &f.es(), &shown, Some(&key)) else { panic!("a change") };
        assert_eq!(k, key);
        assert_eq!(Fixture::names(&fresh), ["Beta", "Gamma"]);
        assert_eq!(read(&f.data(), &key).unwrap(), fresh);
        assert_eq!(difference(&shown, &fresh), "1 games added, 1 removed, 1 systems before, 1 now");
        // es_systems.cfg gone: the rescan fails and the list on screen stays.
        std::fs::remove_file(f.es()).unwrap();
        assert!(matches!(rescan(&f.data(), &f.es(), &fresh, Some(&key)), Rescan::Failed(_)));
        // Damaged instead of gone: the same, never the built-in list swapped in over games that are on screen.
        std::fs::write(f.es(), "<systemList><system><name>gba").unwrap();
        assert!(matches!(rescan(&f.data(), &f.es(), &fresh, Some(&key)), Rescan::Failed(_)));
        // With nothing on screen, the built-in list is what the shelf gets.
        assert!(!matches!(rescan(&f.data(), &f.es(), &[], None), Rescan::Failed(_)));
    }

    /// A gamelist.xml that appears next to the games: the rescan finds the new names (a changed list, which the cache
    /// then holds), and a start from the cache shows them.
    #[test]
    fn a_gamelist_that_appears_is_a_change_the_rescan_brings_in() {
        let f = Fixture::new("gamelist");
        std::fs::write(f.dir.join("roms/gba/sf2ce.gba"), b"x").unwrap();
        let Ok(Start::Scanned { systems, key: Some(key) }) = start(&f.data(), &f.es()) else { panic!("read from the folders") };
        assert_eq!(Fixture::names(&systems), ["Alpha", "Beta", "sf2ce"]);
        write(&f.data(), &key, &systems).unwrap();
        std::fs::write(f.dir.join("roms/gba/gamelist.xml"), "<gameList><game><path>./sf2ce.gba</path><name>Street Fighter II</name></game></gameList>").unwrap();
        let Rescan::Changed { systems: fresh, .. } = rescan(&f.data(), &f.es(), &systems, Some(&key)) else { panic!("a gamelist is a change") };
        assert_eq!(Fixture::names(&fresh), ["Alpha", "Beta", "Street Fighter II"]);
        assert!(matches!(start(&f.data(), &f.es()), Ok(Start::Cached { systems, .. }) if Fixture::names(&systems)[2] == "Street Fighter II"));
        // The same list again: nothing changes.
        assert_eq!(rescan(&f.data(), &f.es(), &fresh, Some(&key)), Rescan::Same);
        // The gamelist goes: the file names are back.
        std::fs::remove_file(f.dir.join("roms/gba/gamelist.xml")).unwrap();
        let Rescan::Changed { systems: back, .. } = rescan(&f.data(), &f.es(), &fresh, Some(&key)) else { panic!("the names come back") };
        assert_eq!(Fixture::names(&back), ["Alpha", "Beta", "sf2ce"]);
    }

    #[test]
    fn the_newest_list_handed_in_stays() {
        let f = Fixture::new("order");
        let key = Key::now(&f.es()).unwrap();
        let one = vec![System { name: "gba".into(), fullname: "GBA".into(), emulator: None, core: None, emulators: vec![], games: vec![Game { name: "One".into(), path: "/r/one.gba".into() }], parts: Vec::new() }];
        let mut two = one.clone();
        two[0].games[0].name = "Two".into();
        // Numbered 2 written first, then 1 (handed in earlier, slower thread): 2 stays.
        let base = SEQ.fetch_add(10, Ordering::SeqCst) + 1;
        write_numbered(&f.data(), &key, &two, base + 2).unwrap();
        write_numbered(&f.data(), &key, &one, base + 1).unwrap();
        assert_eq!(read(&f.data(), &key).unwrap(), two);
    }

    #[test]
    fn a_missing_game_file_gets_a_clear_message() {
        let f = Fixture::new("missing");
        let rom = f.dir.join("roms/gba/Alpha.gba");
        assert_eq!(missing_game("Alpha", &rom), None);
        std::fs::remove_file(&rom).unwrap();
        let msg = missing_game("Alpha", &rom).unwrap();
        assert!(msg.starts_with("Alpha can't start") && msg.contains("\"Alpha.gba\"") && msg.contains("read again"), "{msg}");
        // A folder game (DOS) is there as a folder.
        assert_eq!(missing_game("GBA", &f.dir.join("roms/gba")), None);
    }

    #[test]
    fn warm_boot_rescan_preserves_cached_cartridge_names_without_bouncing_the_shelf() {
        let _guard = crate::library::NAMES_READY_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let prev_ready = crate::library::names_are_ready();
        let f = Fixture::new("warm-rescan-names");
        let roms = f.dir.join("roms/gba");
        let typo = roms.join("Supar Mario Land 2.gba");
        let other = roms.join("Tetris (World).gba");
        std::fs::write(&typo, b"mario-land-two-bytes").unwrap();
        std::fs::write(&other, b"tetris-world-bytes").unwrap();
        let crc = |p: &Path| format!("{:08X}", crate::rom_id::checksums("gba", p).unwrap().unwrap().crc);
        let dat = format!(
            "clrmamepro (\n\tname \"Nintendo - Game Boy Advance\"\n)\n\
             game (\n\tname \"Super Mario Land 2 (USA)\"\n\trom ( name \"a.gba\" size 1 crc {} )\n)\n\
             game (\n\tname \"Tetris (World)\"\n\trom ( name \"b.gba\" size 1 crc {} )\n)\n",
            crc(&typo),
            crc(&other),
        );
        let games = vec![("gba".to_string(), typo.clone()), ("gba".to_string(), other.clone())];
        let first = crate::rom_id::run_until(&f.data(), &games, &|_| Some(dat.clone()), true, || false);
        assert!(first.disk_changed, "initial identification writes new recognized names");
        assert_eq!(first.names.len(), 2);

        // Previous version saved the library cache with recognized cartridge names.
        let identified = crate::library::load_shown_with_known(&f.es(), &f.data(), true).unwrap();
        assert!(identified[0].games.iter().any(|g| g.name == "Super Mario Land 2"));
        let mut old_key = Key::now(&f.es()).unwrap();
        old_key.app = "0.9.0-prev".into();
        write(&f.data(), &old_key, &identified).unwrap();

        // Warm boot starts with `names_ready(false)` until `identify` finishes.
        crate::library::names_ready(false);
        let Ok(Start::Cached { systems: shown, key: cached_key }) = start(&f.data(), &f.es()) else {
            crate::library::names_ready(prev_ready);
            panic!("warm boot should load previous version's cache");
        };
        assert_eq!(shown, identified);

        // Post-first-frame rescan over an unchanged ROM folder must keep recognized titles and only update the key.
        let r = rescan(&f.data(), &f.es(), &shown, Some(&cached_key));
        let Rescan::KeyChanged(new_key) = r else {
            crate::library::names_ready(prev_ready);
            panic!("expected KeyChanged (0 shelf swaps), got {r:?}");
        };
        assert_eq!(rescan(&f.data(), &f.es(), &shown, Some(&new_key)), Rescan::Same);

        // Re-running `rom_id::run_until` over the unchanged ROMs reports `disk_changed == false`.
        let second = crate::rom_id::run_until(&f.data(), &games, &|_| Some(dat.clone()), true, || false);
        assert_eq!(second.hashed, 0);
        assert!(!second.disk_changed, "unchanged ROMs must not report disk_changed");

        // Replacing a ROM with different content and DAT match reports `disk_changed == true`.
        std::fs::write(&typo, b"advance-wars-replacement-bytes").unwrap();
        let dat2 = format!(
            "clrmamepro (\n\tname \"Nintendo - Game Boy Advance\"\n)\n\
             game (\n\tname \"Advance Wars (USA)\"\n\trom ( name \"a.gba\" size 1 crc {} )\n)\n\
             game (\n\tname \"Tetris (World)\"\n\trom ( name \"b.gba\" size 1 crc {} )\n)\n",
            crc(&typo),
            crc(&other),
        );
        // Remove cached DAT table so fetch supplies the updated title.
        let _ = std::fs::remove_file(f.data().join("identify/Nintendo - Game Boy Advance.tsv"));
        let third = crate::rom_id::run_until(&f.data(), &games, &|_| Some(dat2.clone()), true, || false);
        assert!(third.disk_changed, "replaced ROM with new title must report disk_changed");
        crate::library::names_ready(prev_ready);
    }

    /// A new process, as far as `data`'s folder scans go: nothing of them in memory. Only this folder's, for the tests beside it.
    fn new_process(data: &Path) {
        let mut store = dir_store().lock().unwrap_or_else(|e| e.into_inner());
        for key in store.dir_keys.remove(data).unwrap_or_default() {
            store.entries.remove(&key);
        }
        store.loaded_dirs.remove(data);
        store.dirty_dirs.remove(data);
        store.forgotten.remove(data);
    }

    /// Games that came onto the card while their folder's time stayed as it was: an ordinary start trusts the stamps (and
    /// reads no folder), the start after the player's Restart pocket-ui finds them, and the starts after that are quick again.
    #[test]
    fn restart_pocket_ui_finds_games_whose_folder_looks_unchanged_and_other_starts_stay_cached() {
        let f = Fixture::new("restart-ui");
        let (data, es, gba) = (f.data(), f.es(), f.dir.join("roms/gba"));
        std::thread::sleep(std::time::Duration::from_millis(2150)); // The folder settles (`DIR_COARSE_SECS`).
        let shown = start(&data, &es).unwrap().systems().to_vec();
        let key = Key::now(&es).unwrap();
        write(&data, &key, &shown).unwrap();

        std::fs::write(gba.join("Gamma.gba"), b"g").unwrap();
        std::thread::sleep(std::time::Duration::from_millis(2150));
        // The card says the folder is as the last scan left it: its stamp now, in the file the last scan wrote.
        let file = data.join(DIR_CACHE_FILE);
        let mut kept: PersistedDirCache = serde_json::from_slice(&std::fs::read(&file).unwrap()).unwrap();
        for (k, entry) in &mut kept.entries {
            entry.stamp.root = EntryStamp::of(&k.dir).unwrap();
            (entry.stamp.scanned_at_secs, entry.stamp.scanned_at_ns) = DirTreeStamp::now_unix();
        }
        std::fs::write(&file, serde_json::to_vec(&kept).unwrap()).unwrap();

        // An ordinary start: the list at once, no folder read, and nothing new to see.
        new_process(&data);
        crate::library::reset_thread_dir_walks();
        assert!(matches!(start(&data, &es), Ok(Start::Cached { .. })));
        assert_eq!(rescan(&data, &es, &shown, Some(&key)), Rescan::Same);
        assert_eq!(crate::library::thread_dir_walks(), 0, "an ordinary start trusts the folders' stamps");

        // Restart pocket-ui.
        forget_dir_scans(&data);
        assert!(!file.exists());
        // A scan still under way in the ending process leaves nothing for the next one.
        assert!(matches!(rescan(&data, &es, &shown, Some(&key)), Rescan::Changed { .. }));
        assert!(!file.exists(), "the ending process wrote its folder scans again");
        write(&data, &key, &shown).unwrap();
        new_process(&data);
        crate::library::reset_thread_dir_walks();
        assert!(matches!(start(&data, &es), Ok(Start::Cached { .. })), "the first frame needs no folder");
        let Rescan::Changed { systems, .. } = rescan(&data, &es, &shown, Some(&key)) else { panic!("the new game stays unseen") };
        assert_eq!(Fixture::names(&systems), ["Alpha", "Beta", "Gamma"]);
        assert_eq!(crate::library::thread_dir_walks(), 1);

        // And the start after it is an ordinary one again.
        new_process(&data);
        crate::library::reset_thread_dir_walks();
        assert_eq!(rescan(&data, &es, &systems, Some(&key)), Rescan::Same);
        assert_eq!(crate::library::thread_dir_walks(), 0, "once only");
    }

    #[test]
    fn dir_scan_cache_skips_unchanged_folders_and_invalidates_rom_m3u_and_p8_png_changes() {
        let dir = TestDir::new("libcache-dir-mtime");
        let data = dir.join("data");
        let gba = dir.join("roms/gba");
        let psx = dir.join("roms/psx");
        let pico = dir.join("roms/pico-8");
        let pico_carts = pico.join("carts");
        for d in [&data, &gba, &psx, &pico, &pico_carts] {
            std::fs::create_dir_all(d).unwrap();
        }
        std::fs::write(gba.join("Alpha.gba"), b"a").unwrap();
        std::fs::write(gba.join("Beta.gba"), b"b").unwrap();
        std::fs::write(psx.join("RPG (Disc 1).chd"), b"d1").unwrap();
        std::fs::write(psx.join("RPG (Disc 2).chd"), b"d2").unwrap();
        std::fs::write(psx.join("RPG.m3u"), "RPG (Disc 1).chd\nRPG (Disc 2).chd\n").unwrap();
        std::fs::write(pico_carts.join("Celeste.p8.png"), b"\x89PNG\r\n\x1a\ncart").unwrap();

        let es = dir.join("es_systems.cfg");
        std::fs::write(
            &es,
            format!(
                "<systemList>\
                 <system><name>gba</name><fullname>Game Boy Advance</fullname><path>{}</path><extension>.gba</extension></system>\
                 <system><name>psx</name><fullname>PlayStation</fullname><path>{}</path><extension>.chd .m3u .cue</extension></system>\
                 <system><name>pico-8</name><fullname>PICO-8</fullname><path>{}</path><extension>.p8 .png</extension></system>\
                 </systemList>",
                gba.display(),
                psx.display(),
                pico.display(),
            ),
        )
        .unwrap();

        // 1. Freshly created dirs (< 2s old) are unsettled: initial scan walks all 3, and immediate
        //    second scan ALSO safely walks (FAT32 coarse-mtime / same-tick guard).
        crate::library::reset_thread_dir_walks();
        let initial = crate::library::load_shown(&es, &data).unwrap();
        assert_eq!(crate::library::thread_dir_walks(), 3, "cold scan walks all 3 system dirs");
        assert_eq!(initial.len(), 3);

        crate::library::reset_thread_dir_walks();
        let racy = crate::library::load_shown(&es, &data).unwrap();
        assert_eq!(racy, initial);
        assert_eq!(crate::library::thread_dir_walks(), 3, "unsettled (<2s) dirs must re-walk safely");

        // 2. Wait >2s so filesystem mtime/ctime are genuinely settled (no fake clock cheating!).
        std::thread::sleep(std::time::Duration::from_millis(2150));
        let key = Key::now(&es).unwrap();
        crate::library::reset_thread_dir_walks();
        let settled = crate::library::load_shown(&es, &data).unwrap();
        assert_eq!(settled, initial);
        assert_eq!(crate::library::thread_dir_walks(), 3, "first settled scan records settled timestamps");
        write(&data, &key, &settled).unwrap();
        assert!(data.join(DIR_CACHE_FILE).is_file(), "dir scan cache persisted alongside library cache");

        // 3. Warm in-memory hit AND cold-restart disk-cache hit walk ZERO system dirs!
        crate::library::reset_thread_dir_walks();
        assert_eq!(rescan(&data, &es, &settled, Some(&key)), Rescan::Same);
        assert_eq!(crate::library::thread_dir_walks(), 0, "warm rescan over settled folders walks 0 dirs");

        clear_dir_scan_memory();
        crate::library::reset_thread_dir_walks();
        assert_eq!(rescan(&data, &es, &settled, Some(&key)), Rescan::Same);
        assert_eq!(crate::library::thread_dir_walks(), 0, "cold restart loads persisted dir cache and walks 0 dirs");

        // 4. Adding a ROM to gba/ walks ONLY gba/ (1 walk), leaving psx/ and pico-8/ cached!
        std::fs::write(gba.join("Gamma.gba"), b"g").unwrap();
        crate::library::reset_thread_dir_walks();
        let Rescan::Changed { systems: after_add, .. } = rescan(&data, &es, &settled, Some(&key)) else {
            panic!("adding Gamma.gba must invalidate gba");
        };
        assert_eq!(crate::library::thread_dir_walks(), 1, "only changed gba folder walks on add");
        let gba_names = |s: &[System]| s.iter().find(|x| x.name == "gba").unwrap().games.iter().map(|g| g.name.clone()).collect::<Vec<_>>();
        assert_eq!(gba_names(&after_add), ["Alpha", "Beta", "Gamma"]);

        // 5. Renaming & deleting ROMs in gba/ invalidates immediately.
        std::fs::rename(gba.join("Beta.gba"), gba.join("Delta.gba")).unwrap();
        std::fs::remove_file(gba.join("Alpha.gba")).unwrap();
        crate::library::reset_thread_dir_walks();
        let Rescan::Changed { systems: after_ren, .. } = rescan(&data, &es, &after_add, Some(&key)) else {
            panic!("renaming/deleting in gba must invalidate");
        };
        assert_eq!(crate::library::thread_dir_walks(), 1, "only changed gba folder walks on rename/delete");
        assert_eq!(gba_names(&after_ren), ["Delta", "Gamma"]);

        // Wait for gba to settle so subsequent psx/pico-8 checks isolate exactly 1 walk each.
        std::thread::sleep(std::time::Duration::from_millis(2150));
        assert_eq!(rescan(&data, &es, &after_ren, Some(&key)), Rescan::Same);

        // 6. Editing RPG.m3u IN PLACE (same directory entries, pointing to missing disc!) invalidates ONLY psx/!
        std::fs::write(psx.join("RPG.m3u"), "MissingDisc.chd\n").unwrap();
        crate::library::reset_thread_dir_walks();
        let Rescan::Changed { systems: after_m3u, .. } = rescan(&data, &es, &after_ren, Some(&key)) else {
            panic!("in-place .m3u edit must invalidate psx");
        };
        assert_eq!(crate::library::thread_dir_walks(), 1, "only psx walks when .m3u changes in place");
        let psx_names: Vec<String> = after_m3u.iter().find(|x| x.name == "psx").unwrap().games.iter().map(|g| g.name.clone()).collect();
        // With RPG.m3u broken, Disc 1 and Disc 2 are no longer hidden by the playlist.
        assert_eq!(psx_names, ["RPG (Disc 1)", "RPG (Disc 2)"]);

        // 7. Adding a .p8.png in pico-8/carts/ subfolder invalidates ONLY pico-8/!
        std::thread::sleep(std::time::Duration::from_millis(2150));
        assert_eq!(rescan(&data, &es, &after_m3u, Some(&key)), Rescan::Same);
        std::fs::write(pico_carts.join("PicoGolf.p8.png"), b"\x89PNG\r\n\x1a\ngolf").unwrap();
        crate::library::reset_thread_dir_walks();
        let Rescan::Changed { systems: after_p8, .. } = rescan(&data, &es, &after_m3u, Some(&key)) else {
            panic!("new .p8.png in subfolder must invalidate pico-8");
        };
        assert_eq!(crate::library::thread_dir_walks(), 1, "only pico-8 walks when carts/.p8.png changes");
        let p8_names: Vec<String> = after_p8.iter().find(|x| x.name == "pico-8").unwrap().games.iter().map(|g| g.name.clone()).collect();
        assert_eq!(p8_names, ["Celeste", "PicoGolf"]);

        // 8. Corrupt persisted dir cache falls back gracefully to full scan without error.
        std::fs::write(data.join(DIR_CACHE_FILE), b"{corrupt json").unwrap();
        clear_dir_scan_memory();
        crate::library::reset_thread_dir_walks();
        assert_eq!(rescan(&data, &es, &after_p8, Some(&key)), Rescan::Same);
        assert_eq!(crate::library::thread_dir_walks(), 3, "corrupt dir cache falls back to full walk");
    }

    #[test]
    fn case_insensitive_sort_matches_to_lowercase_for_ascii_and_unicode() {
        let samples = ["zeta", "Alpha", "beta", "ALPHA", "Über", "uber", "Äpfel", "apfel", "1942", "Öl"];
        let mut by_cmp: Vec<&str> = samples.to_vec();
        by_cmp.sort_by(|a, b| crate::library::cmp_ignore_case(a, b));
        let mut by_lower: Vec<&str> = samples.to_vec();
        by_lower.sort_by_key(|s| s.to_lowercase());
        assert_eq!(by_cmp, by_lower);
    }
}
