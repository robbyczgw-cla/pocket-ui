//! Settings → Backup & reset: pocket-ui's settings and library notes copied to a dated folder on the card, put back
//! from one, and pocket-ui's settings back to how they start (after an automatic backup).
//!
//! Only pocket-ui's own files, by name (`SETTINGS_FILES`, `SERVICE_FILES`, `LIBRARY_FILES`, `MEDIA_FILES`, `SETTINGS_DIRS`): never the
//! games, saves or states (those have `backup_saves`), never a file of ROCKNIX (system.cfg included), never secrets (the file-sharing password in
//! `share/`, the RetroAchievements token), never what the Store installed (`store/` must match the files on the card)
//! nor the notes pocket-ui uses to undo CPU and fan changes (`restore.json` and friends), which describe the running
//! system and not a choice. A backup folder holds copies of those files and a `backup.json` listing them; a restore
//! reads only names of the list above, so a folder changed on the network share can't write anywhere else.
//! Every call reads and writes files: run them on a thread.

use crate::durable::{self, Change};
use crate::fsutil::dirfd::DirFd;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Where backups go: next to ROCKNIX's own (`/storage/roms/backup`), on the games part of the card, so they outlive
/// ROCKNIX's factory reset and can be copied to a computer over file sharing (password protected).
pub const ROOT: &str = "/storage/roms/backup/pocket-ui";
/// The list in every backup folder.
pub const MANIFEST: &str = "backup.json";

/// pocket-ui's settings: what a reset puts back to the start.
pub const SETTINGS_FILES: &[&str] = &[
    "settings.json",
    "sleep.json",
    "sounds.json",
    "haptics.json",
    "leds.json",
    "performance.json",
    "curator.json",
    crate::curator::store::FILE,
    "display.json",
    "night-light.json",
    "shelf_space.json",
    "controllers.json",
    "brick-keys.json",
    "brick-lights.json",
];
/// Settings per console and per game (Options in the pause menu): reset too.
pub const SETTINGS_DIRS: &[&str] = &["game-settings", "core-options", "cheats"];
/// Settings of services that keep their own state elsewhere (Syncthing's folders, the Tailscale name): backed up and
/// restored, but a reset leaves them, so it never switches a service off or renames the device.
pub const SERVICE_FILES: &[&str] = &["sync.json", "tailscale.json", "web.json"];
/// The library's notes: play status, notes, time played, stickers, favourites, recent games, emulator fallbacks,
/// active soft-patch assignments (kept across settings reset so patch-isolated saves are never orphaned), paired PCs.
/// Backed up and restored; a reset keeps them.
pub const LIBRARY_FILES: &[&str] = &["library.json", "favorites.json", "recents.json", "fallback.json", "softpatches.json", "moonlight-pcs.json"];
/// Where Pocket Media's films are. In a class of its own because a restore without it must leave it alone: a backup without it (made
/// before there was Pocket Media, or before anything was played) says nothing about these places, so its restore leaves
/// them alone. One that has it goes the store's own way (`pocket_media::progress`), which nothing else may write past.
pub const MEDIA_FILES: &[&str] = &[crate::pocket_media::progress::FILE];

/// Why a backup was made.
#[derive(Clone, Copy, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum Reason {
    /// Settings → Backup & reset → Back up now.
    Manual,
    /// Made by Reset settings before it reset anything.
    BeforeReset,
    /// Made by Restore before it put an older backup back.
    BeforeRestore,
}

impl Reason {
    pub fn label(self) -> &'static str {
        match self {
            Reason::Manual => "Backup",
            Reason::BeforeReset => "Before reset",
            Reason::BeforeRestore => "Before restore",
        }
    }
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Manifest {
    pub version: u32,
    /// Unix time in seconds.
    pub created: u64,
    pub reason: Reason,
    /// pocket-ui's version that made it.
    pub app: String,
    /// The files, relative to the data folder.
    pub files: Vec<String>,
}

/// A backup on the card.
#[derive(Clone, Debug, PartialEq)]
pub struct Backup {
    pub dir: PathBuf,
    pub manifest: Manifest,
    pub bytes: u64,
}

impl Backup {
    pub fn when(&self) -> String {
        when_text(self.manifest.created)
    }
}

/// "23 Oct 2026, 14:20" in the device's time zone.
pub fn when_text(unix: u64) -> String {
    let t = local(unix);
    const MONTHS: [&str; 12] = ["Jan", "Feb", "Mar", "Apr", "May", "Jun", "Jul", "Aug", "Sep", "Oct", "Nov", "Dec"];
    format!("{} {} {}, {:02}:{:02}", t.2, MONTHS[(t.1 as usize).saturating_sub(1).min(11)], t.0, t.3, t.4)
}

/// (year, month 1-12, day, hour, minute) of a Unix time in the device's time zone.
pub fn local(unix: u64) -> (i32, i32, i32, i32, i32) {
    let t = unix as libc::time_t;
    // SAFETY: localtime_r only writes into the struct handed in.
    let mut tm: libc::tm = unsafe { std::mem::zeroed() };
    if unsafe { libc::localtime_r(&t, &mut tm) }.is_null() {
        return (1970, 1, 1, 0, 0);
    }
    (tm.tm_year + 1900, tm.tm_mon + 1, tm.tm_mday, tm.tm_hour, tm.tm_min)
}

/// A file name of the lists above, or a plain file under one of `SETTINGS_DIRS`: the only names a backup holds and
/// a restore writes.
pub fn allowed(rel: &str) -> bool {
    let p = Path::new(rel);
    let plain = !rel.is_empty() && p.components().all(|c| matches!(c, std::path::Component::Normal(_))) && !rel.contains('\\');
    if !plain {
        return false;
    }
    let mut parts = rel.split('/');
    let first = parts.next().unwrap_or("");
    match parts.next() {
        None => [SETTINGS_FILES, SERVICE_FILES, LIBRARY_FILES, MEDIA_FILES].iter().any(|list| list.contains(&first)),
        Some(_) => SETTINGS_DIRS.contains(&first) && !downloaded(rel),
    }
}

/// What a download keeps in a settings folder: Android's cheat database (`cheat_data::android_pack`, its description and
/// a download's leftovers) lies right in `cheats/`, whose settings are one folder down (`cheats/<system>/<game>.json`).
/// Like what the Store installed it is no choice: never in a backup, never written by a restore, kept by a reset.
pub fn downloaded(rel: &str) -> bool {
    rel.strip_prefix("cheats/").is_some_and(|rest| !rest.contains('/'))
}

/// Every plain file of `data_dir` under the settings folders (no links, nothing that isn't a regular file). A file there comes
/// with its `.bak`, both under their own names. What the card can't tell is an error, never a file that isn't there: a restore
/// replaces it, and the backup made before would be the only place to miss it.
fn in_folders(data_dir: &Path) -> Result<Vec<String>, String> {
    let mut out: Vec<String> = Vec::new();
    for dir in SETTINGS_DIRS {
        let mut stack = vec![PathBuf::from(dir)];
        while let Some(rel) = stack.pop() {
            let failed = |e: std::io::Error| format!("{}: {e}", rel.display());
            let rd = match std::fs::read_dir(data_dir.join(&rel)) {
                Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => continue,
                other => other.map_err(failed)?,
            };
            for e in rd {
                let e = e.map_err(failed)?;
                let Some(m) = durable::look(&e.path()).map_err(failed)? else { continue };
                let child = rel.join(e.file_name());
                if m.is_dir() {
                    stack.push(child);
                } else if m.is_file() {
                    if let Some(s) = child.to_str().filter(|s| allowed(s)) {
                        out.push(s.to_string());
                    }
                }
            }
        }
    }
    Ok(out)
}

/// When the reader of a settings file goes to its `.bak`.
#[derive(Clone, Copy, PartialEq)]
enum Spare {
    /// The file is there and damaged. Without it there is nothing saved, whatever its copy says (`fsutil::read_kept`).
    Damaged,
    /// Also when the file is gone (`list_guard::read`).
    DamagedOrGone,
    /// Never: only the file itself is read.
    Never,
}

fn reads_as<T: serde::de::DeserializeOwned>(bytes: &[u8]) -> bool {
    serde_json::from_slice::<T>(bytes).is_ok()
}

/// `library.json` as `library_meta` reads it (its own type is private there;
/// `the_way_back_takes_what_the_lists_own_readers_take` holds the two together).
#[derive(serde::Deserialize)]
#[allow(dead_code)]
struct Library {
    version: u32,
    games: std::collections::BTreeMap<String, crate::library_meta::GameMeta>,
    #[serde(default)]
    stickers: Vec<crate::library_meta::Sticker>,
    #[serde(default)]
    preferred: std::collections::BTreeMap<String, String>,
}

/// How pocket-ui reads `file`, one of the names a restore replaces together with its `.bak`: when the copy counts, and whether
/// these bytes are what it saved there. JSON of another shape is as damaged to it as half a file. The bytes go straight into the
/// type that reader uses, never through a `Value` first: that one takes a field that is there twice, the type doesn't.
fn reader(file: &str) -> (Spare, fn(&[u8]) -> bool) {
    use serde_json::Value;
    use std::collections::BTreeMap;
    match file {
        "library.json" => (Spare::DamagedOrGone, reads_as::<Library>),
        "favorites.json" => (Spare::DamagedOrGone, reads_as::<Vec<crate::favorites::Favorite>>),
        crate::curator::prefs::FILE => (Spare::DamagedOrGone, reads_as::<crate::curator::prefs::Prefs>),
        crate::curator::store::FILE => (Spare::Damaged, crate::curator::store::is_saved),
        crate::settings::FILE => (Spare::Damaged, reads_as::<crate::settings::Settings>),
        "sleep.json" => (Spare::Damaged, reads_as::<crate::sleep::Config>),
        "sounds.json" => (Spare::Damaged, reads_as::<crate::ui_sound::Config>),
        "leds.json" => (Spare::Damaged, reads_as::<crate::leds::Config>),
        crate::perf_fan::FILE => (Spare::Damaged, reads_as::<crate::perf_fan::Prefs>),
        crate::display::Look::FILE => (Spare::Damaged, reads_as::<crate::display::Look>),
        crate::night_light::FILE => (Spare::Damaged, reads_as::<crate::night_light::Prefs>),
        #[cfg(feature = "brick")]
        "brick-keys.json" => (Spare::Damaged, reads_as::<crate::brick_hw::FKeys>),
        #[cfg(feature = "brick")]
        "brick-lights.json" => (Spare::Damaged, reads_as::<crate::brick_hw::Lights>),
        "sync.json" => (Spare::Damaged, reads_as::<crate::sync::Prefs>),
        "tailscale.json" => (Spare::Damaged, reads_as::<crate::tailscale::Prefs>),
        "web.json" => (Spare::Damaged, reads_as::<crate::web::Prefs>),
        "recents.json" => (Spare::Damaged, reads_as::<Vec<crate::recents::Recent>>),
        "fallback.json" => (Spare::Damaged, reads_as::<Vec<Value>>),
        crate::softpatch::CHOICES_FILE => (Spare::Damaged, reads_as::<BTreeMap<String, String>>),
        crate::moonlight::PCS_FILE => (Spare::Damaged, reads_as::<Vec<String>>),
        crate::pad::bindings::FILE => (Spare::Never, reads_as::<crate::pad::bindings::Profiles>),
        // haptics.json and shelf_space.json. On another device than the Brick also its two files, which nothing reads there.
        _ => (Spare::Never, reads_as::<Value>),
    }
}

/// Whether pocket-ui reads `bytes` as its `file`, a name in the data directory.
pub(crate) fn readable(file: &str, bytes: &[u8]) -> bool {
    reader(file).1(bytes)
}

/// What `rel` in `data_dir` holds, None when nothing has the name. One read, and no answer is an error, as is anything but a
/// plain file: what can't be read can't be kept, and a restore removes it.
fn held(data_dir: &Path, rel: &str) -> Result<Option<Vec<u8>>, String> {
    let path = data_dir.join(rel);
    let bytes = match durable::look(&path) {
        Ok(None) => Ok(None),
        Ok(Some(_)) => crate::fsutil::read_to_put_back(&path),
        Err(e) => Err(e),
    };
    bytes.map_err(|e| format!("{rel}: {e}"))
}

/// Everything a backup takes, read once ([`way_back`]).
struct WayBack {
    /// By its name in the backup: what pocket-ui reads today, whether that came from the file or from its `.bak`.
    files: std::collections::BTreeMap<String, Vec<u8>>,
    /// What nothing can read: a damaged file whose copy is in `files`, or a copy no reader takes. It lies in the backup's folder
    /// without being in its list, so no restore writes it, and it isn't lost either.
    beside: Vec<(String, Vec<u8>)>,
}

/// The files of `data_dir` as pocket-ui reads them. Before a restore or a reset something under one of the names that is no plain
/// file is an error, a backup by hand goes on without it. `films` as in [`create_with`]: without them a restore or a reset leaves
/// the films' places alone, so the backup made before says nothing about them either. The list alone would be an old one (what
/// was played since is in the journals), and undoing the restore would turn the places back to it.
fn way_back(data_dir: &Path, reason: Reason, films: Option<&[u8]>) -> Result<WayBack, String> {
    let by_hand = reason == Reason::Manual;
    let held = |data_dir: &Path, rel: &str| match durable::look(&data_dir.join(rel)) {
        Ok(Some(m)) if by_hand && !m.is_file() => Ok(None),
        _ => held(data_dir, rel),
    };
    let mut all = WayBack { files: Default::default(), beside: Vec::new() };
    for file in SETTINGS_FILES.iter().chain(SERVICE_FILES).chain(LIBRARY_FILES) {
        let (spare, good) = reader(file);
        let own = held(data_dir, file)?;
        if own.as_deref().is_some_and(good) {
            all.files.extend(own.map(|b| (file.to_string(), b)));
            continue;
        }
        let copy = held(data_dir, &format!("{file}.bak"))?;
        let counts = match spare {
            Spare::Damaged => own.is_some(),
            Spare::DamagedOrGone => true,
            Spare::Never => false,
        };
        let (read, rest) = if counts && copy.as_deref().is_some_and(good) { (copy, (own, "damaged")) } else { (own, (copy, "bak")) };
        all.files.extend(read.map(|b| (file.to_string(), b)));
        if let (Some(bytes), ending) = rest {
            all.beside.push((format!("{file}.{ending}"), bytes));
        }
    }
    for file in in_folders(data_dir)? {
        // Gone since the folder was listed: then nothing is there to lose.
        if let Some(bytes) = held(data_dir, &file)? {
            all.files.insert(file, bytes);
        }
    }
    for file in MEDIA_FILES {
        if !by_hand && films.is_none() {
            continue;
        }
        let ours = held(data_dir, file)?;
        let bytes = films.map(<[u8]>::to_vec).or(ours);
        all.files.extend(bytes.map(|b| (file.to_string(), b)));
    }
    Ok(all)
}

/// The folder name of a backup made at `unix`: "2026-10-23_1420", with "-2", "-3" when there is one already.
pub(crate) fn folder_name(root: &Path, unix: u64) -> PathBuf {
    let (y, mo, d, h, mi) = local(unix);
    let base = format!("{y:04}-{mo:02}-{d:02}_{h:02}{mi:02}");
    let mut dir = root.join(&base);
    let mut n = 2;
    while dir.exists() {
        dir = root.join(format!("{base}-{n}"));
        n += 1;
    }
    dir
}

/// Said when the card writer still has pocket-ui's lists waiting after `fsutil::SETTLE_LIMIT` (`create`).
pub const CARD_NOT_ANSWERING: &str = "The SD card isn't answering. Nothing was changed.";

/// Said when a restore would lose places in films that found no room in the list, and so none in the backup made before.
const FILMS_FULL: &str = "Your watch history is full. Remove some titles from it first. Nothing was changed.";

/// Copies pocket-ui's settings and library notes from `data_dir` into a new dated folder under `root`.
pub fn create(data_dir: &Path, root: &Path, reason: Reason, now: u64, app: &str) -> Result<Backup, String> {
    create_with(data_dir, root, reason, now, app, None)
}

/// It holds what pocket-ui reads now ([`way_back`]). Before a restore or a reset it is the only way back: then it is read again and
/// proven to be on the card with its folder's name, or there is none.
/// `films`: the list of the films' places as the store has it, when that is about to be replaced. Then it holds exactly this one.
fn create_with(data_dir: &Path, root: &Path, reason: Reason, now: u64, app: &str, films: Option<&[u8]>) -> Result<Backup, String> {
    // The lists a game's end hands to the card writer are copied as they are now, not as they were. A writer that doesn't
    // get them onto the card in time (`fsutil::SETTLE_LIMIT`): no backup, and so no restore either, whose files a write
    // still waiting would put back over (review of the bounded settle).
    if !crate::fsutil::settle() {
        return Err(CARD_NOT_ANSWERING.to_string());
    }
    let refused = |e: String| format!("The backup couldn't be written ({e}). Nothing was changed.");
    let back = way_back(data_dir, reason, films).map_err(|e| match reason {
        Reason::BeforeReset => {
            eprintln!("reset: {e}");
            NOT_RESET.to_string()
        }
        _ => refused(e),
    })?;
    let only_way_back = reason != Reason::Manual;
    let files: Vec<String> = back.files.keys().cloned().collect();
    let is_films = |rel: &str| MEDIA_FILES.contains(&rel);
    // Anywhere else a card that can't prove its syncs still gets its backup.
    match durable::ensure_path(root, None) {
        Err(e) if only_way_back => return Err(refused(format!("{}: {e}", root.display()))),
        _ => {}
    }
    let dir = folder_name(root, now);
    let tmp = root.join(format!(".making-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let mut bytes = 0;
    let mut named = false;
    let copied = (|| {
        let open = |dir: &Path| DirFd::open_root_no_follow(dir).map_err(|e| format!("{}: {e}", dir.display()));
        let making = open(&tmp)?;
        let mut proven = true;
        for (rel, data) in &back.files {
            bytes += data.len() as u64;
            if is_films(rel) {
                proven &= durable::create_new(&making, rel, data).map_err(|e| format!("{rel}: {e}"))?.1.proven;
                continue;
            }
            let to = tmp.join(rel);
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
            }
            crate::fsutil::write_atomic_bulk(&to, data).map_err(|e| format!("{rel}: {e}"))?;
        }
        for (name, bytes) in &back.beside {
            crate::fsutil::write_atomic_bulk(&tmp.join(name), bytes).map_err(|e| format!("{name}: {e}"))?;
        }
        let manifest = Manifest { version: 1, created: now, reason, app: app.to_string(), files: files.clone() };
        // Plain, without write_json's .bak twin: the folder holds what its list names and the list.
        let json = serde_json::to_vec_pretty(&manifest).map_err(|e| format!("{MANIFEST}: {e}"))?;
        // The names of the folders inside, the inner ones first; the one all of it is in is synced with the list.
        let inside: std::collections::BTreeSet<&Path> = files.iter().flat_map(|f| Path::new(f).ancestors().skip(1)).filter(|p| !p.as_os_str().is_empty()).collect();
        for folder in inside.iter().rev() {
            proven &= durable::sync_dir(&open(&tmp.join(folder))?, Change::Grew).map_err(|e| format!("{}: {e}", folder.display()))?.proven;
        }
        proven &= durable::create_new(&making, MANIFEST, &json).map_err(|e| format!("{MANIFEST}: {e}"))?.1.proven;
        // Whole or not at all: the folder gets its dated name only once everything is in it.
        std::fs::rename(&tmp, &dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        named = true;
        let backups = DirFd::open_root_allow_mount(root).map_err(|e| format!("{}: {e}", root.display()))?;
        proven &= durable::sync_dir(&backups, Change::Grew).map_err(|e| format!("{}: {e}", dir.display()))?.proven;
        if only_way_back {
            if !proven {
                return Err(durable::Refused::ProvesNothing.to_string());
            }
            // As the way back will read it: from the folder with its name, the list first.
            let list: Manifest = serde_json::from_slice(&std::fs::read(dir.join(MANIFEST)).map_err(|e| format!("{MANIFEST}: {e}"))?).map_err(|e| format!("{MANIFEST}: {e}"))?;
            if list != manifest {
                return Err(format!("{MANIFEST}: {}", durable::Refused::OtherBytes));
            }
            let beside = back.beside.iter().map(|(name, bytes)| (name, bytes));
            for (name, bytes) in back.files.iter().chain(beside) {
                crate::fsutil::verify_on_card(&dir.join(name), bytes).map_err(|e| format!("{name}: {e}"))?;
            }
        }
        Ok::<Manifest, String>(manifest)
    })();
    match copied {
        Ok(manifest) => Ok(Backup { dir, manifest, bytes }),
        Err(e) => {
            let _ = std::fs::remove_dir_all(if named { &dir } else { &tmp });
            Err(refused(e))
        }
    }
}

/// The backups under `root`, newest first; folders without a readable list are not backups.
pub fn list(root: &Path) -> Vec<Backup> {
    let Ok(rd) = std::fs::read_dir(root) else { return Vec::new() };
    let mut out: Vec<Backup> = rd
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.') && e.path().symlink_metadata().is_ok_and(|m| m.is_dir()))
        .filter_map(|e| {
            let manifest: Manifest = serde_json::from_slice(&std::fs::read(e.path().join(MANIFEST)).ok()?).ok()?;
            let bytes = manifest.files.iter().filter(|f| allowed(f)).filter_map(|f| std::fs::metadata(e.path().join(f)).ok()).map(|m| m.len()).sum();
            Some(Backup { dir: e.path(), manifest, bytes })
        })
        .collect();
    out.sort_by(|a, b| b.manifest.created.cmp(&a.manifest.created).then(b.dir.cmp(&a.dir)));
    out
}

/// Said to whoever finds the settings being replaced, and by a restore or a reset that waited in vain for another writer.
pub const BUSY: &str = "Something is still busy. Please try again in a moment.";

/// How long a restore or a reset waits for another writer.
const BUSY_LIMIT: Duration = Duration::from_secs(30);

/// The data folders someone writes a whole set of files to now.
static WRITING: std::sync::Mutex<Vec<PathBuf>> = std::sync::Mutex::new(Vec::new());
static WRITTEN: std::sync::Condvar = std::sync::Condvar::new();

/// The right to write a set of pocket-ui's own files in a data folder, for one at a time: a restore, a reset, or a migration
/// from a browser (`web::migration_bundle`). It goes with the value. Between threads only, because no other process writes them
/// while no game runs. Who saves a single file doesn't ask for it: the App keeps its own thread's saves back
/// (`app_backup`), and any other is found by [`Swap`].
pub struct Writing(PathBuf);

impl Drop for Writing {
    fn drop(&mut self) {
        WRITING.lock().unwrap_or_else(|e| e.into_inner()).retain(|dir| *dir != self.0);
        WRITTEN.notify_all();
    }
}

/// [`Writing`] in `data_dir` if nobody has it now.
pub fn try_writing(data_dir: &Path) -> Option<Writing> {
    writing(data_dir, Duration::ZERO)
}

fn writing(data_dir: &Path, limit: Duration) -> Option<Writing> {
    let dir = data_dir.canonicalize().unwrap_or_else(|_| data_dir.to_path_buf());
    let until = Instant::now() + limit;
    let mut taken = WRITING.lock().unwrap_or_else(|e| e.into_inner());
    while taken.contains(&dir) {
        let left = until.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return None;
        }
        taken = WRITTEN.wait_timeout(taken, left).unwrap_or_else(|e| e.into_inner()).0;
    }
    taken.push(dir.clone());
    Some(Writing(dir))
}

/// Puts a backup back: every listed name (`allowed` only, plain files only) is copied into `data_dir`, and what the
/// backup didn't have is removed, so settings and library are as they were then. Makes a backup of now first
/// (`Reason::BeforeRestore`, under `root`), so a restore can be undone; without one that is proven nothing is replaced.
/// Returns that backup. The places in Pocket Media's films are replaced only by a backup that has some (`MEDIA_FILES`), and so are
/// the smart shelves with exclusions: a backup from before there were any says nothing about them.
pub fn restore(data_dir: &Path, backup: &Path, root: &Path, now: u64, app: &str) -> Result<Backup, String> {
    restore_with(data_dir, backup, root, now, app, || ())
}

/// [`restore`], with `kept` called between its two halves: the backup of now is proven on the card, and nothing is replaced
/// yet. What is saved from then on is in no backup, so it stops the restore ([`Swap`]).
pub fn restore_with(data_dir: &Path, backup: &Path, root: &Path, now: u64, app: &str, kept: impl Fn()) -> Result<Backup, String> {
    let _writing = writing(data_dir, BUSY_LIMIT).ok_or(BUSY)?;
    let manifest: Manifest = serde_json::from_slice(&std::fs::read(backup.join(MANIFEST)).map_err(|e| format!("{MANIFEST}: {e}"))?)
        .map_err(|e| format!("The backup's list can't be read ({e}). Nothing was changed."))?;
    // The films' places have a way of their own, so no name of theirs may be left among the files that are only copied.
    let (media, files): (Vec<&String>, Vec<&String>) = manifest.files.iter().filter(|f| allowed(f)).partition(|f| MEDIA_FILES.contains(&f.as_str()));
    if media.len() > 1 {
        return Err(format!("The backup's list can't be read ({} is named twice). Nothing was changed.", media[0]));
    }
    // Everything is read before anything changes: a damaged backup leaves the settings as they are.
    let read = |rel: &String| {
        let from = backup.join(rel);
        if !from.symlink_metadata().is_ok_and(|m| m.is_file()) {
            return Err(format!("{rel} is missing from the backup. Nothing was changed."));
        }
        std::fs::read(&from).map_err(|e| format!("{rel}: {e}. Nothing was changed."))
    };
    // By name: one the list has twice is still one file.
    let mut new = files.into_iter().map(|rel| Ok((rel.clone(), read(rel)?))).collect::<Result<std::collections::BTreeMap<_, _>, String>>()?;
    use crate::curator::store;
    // Until this returns no sync reads the smart shelves, which may all go back.
    let _shelves = store::writing(data_dir).map_err(|e| format!("{}: {e}. Nothing was changed.", store::FILE))?;
    // As new shelves, or Library data would take away again what was deleted since. Without any in the backup, or when nothing can
    // read them there, those of today stay.
    let shelves = new.remove(store::FILE).and_then(|bytes| store::shelves_in(&bytes));
    let shelves = shelves.map(|all| store::brought_back(all, data_dir)).transpose().map_err(|e| format!("{}: {e}. Nothing was changed.", store::FILE))?;
    let stay = [store::FILE];
    let keep: &[&str] = match shelves.flatten() {
        Some(bytes) => {
            new.insert(store::FILE.to_string(), bytes);
            &[]
        }
        None => &stay,
    };
    let media = media.first().map(|rel| Ok::<_, String>((rel, read(rel)?))).transpose()?;
    let was = saved(data_dir, true)?;
    use crate::pocket_media::progress::{FromBackup, Store, Trouble, Unclear};
    let unchanged = |e: Trouble| match e {
        Trouble::Full => FILMS_FULL.to_string(),
        Trouble::Unclear(Unclear::Unreadable, _) => CARD_NOT_ANSWERING.to_string(),
        e => format!("{e}. Nothing was changed."),
    };
    // Whether the films' places can be replaced comes first: something may still play, or the backup made before couldn't hold
    // all of them.
    let (films, before) = match media {
        None => (None, create(data_dir, root, Reason::BeforeRestore, now, app)?),
        Some((rel, bytes)) => {
            let new = FromBackup::read(bytes).ok_or_else(|| format!("{rel}. Nothing was changed."))?;
            let mut store = Store::new(data_dir).stopped(|| ()).map_err(unchanged)?;
            let films = store.adopt().map_err(unchanged)?;
            let before = create_with(data_dir, root, Reason::BeforeRestore, now, app, films.as_deref())?;
            (Some((store, new)), before)
        }
    };
    kept();
    let mut swap = Swap::begin(data_dir, true, keep, new.into_iter().collect())?;
    // Their places last: a card that refuses them still gets the old files back.
    let done = swap.out(&was).and_then(|()| swap.put_in()).and_then(|()| match films {
        Some((store, new)) => store.restore(new).map_err(|e| if let Trouble::Unfinished(_) = e { e.to_string() } else { unchanged(e) }),
        None => Ok(()),
    });
    if let Err(why) = done {
        return Err(swap.back().map_or_else(|e| e, |()| why));
    }
    swap.end();
    Ok(before)
}

/// Each file a restore replaces (`all`) or a reset, with what the card says of it.
type Saved = Vec<(String, Option<crate::fsutil::Stamp>)>;

/// The files as they are saved now, once the card writer has put away what it holds.
fn saved(data_dir: &Path, all: bool) -> Result<Saved, String> {
    if !crate::fsutil::settle() {
        return Err(CARD_NOT_ANSWERING.to_string());
    }
    stamps(data_dir, all).map_err(|e| format!("The backup couldn't be written ({e}). Nothing was changed."))
}

/// [`Saved`] of the files in `dir`: the data folder, or [`Swap`]'s with the old ones.
fn stamps(dir: &Path, all: bool) -> Result<Saved, String> {
    let mut names = names(all);
    let mut folders = in_folders(dir)?;
    folders.sort();
    names.extend(folders);
    Ok(names.into_iter().map(|name| (name.clone(), crate::fsutil::stamp(&dir.join(name)))).collect())
}

/// pocket-ui's settings (and with `all`, the service settings and the library's notes too), each with its `.bak`, so nothing
/// comes back from that one. Without what is in the settings folders.
fn names(all: bool) -> Vec<String> {
    let more: &[&[&str]] = if all { &[SERVICE_FILES, LIBRARY_FILES] } else { &[] };
    SETTINGS_FILES.iter().chain(more.iter().copied().flatten()).flat_map(|f| [f.to_string(), format!("{f}.bak")]).collect()
}

fn meanwhile(name: &str) -> String {
    format!("The backup couldn't be written ({name}: saved again meanwhile). Nothing was changed.")
}

/// Where a restore or a reset has the old and the new files while they change places, beside them on the same file system.
const SWAP: &str = ".replacing";

/// The old files and the new ones of a restore or a reset while they change places. All the new ones are on the card before an
/// old one goes. The old ones are moved, not removed: whoever saves by name can't reach them any more, so there it is certain
/// whether they still are what the backup made before has. What is saved under one of the names after that stands in the way of
/// the new file. Either way everything goes back, and nothing that was saved is lost, whoever saved it.
struct Swap<'a> {
    data_dir: &'a Path,
    all: bool,
    /// The files that stay (with their `.bak`).
    keep: &'a [&'a str],
    new: Vec<(String, Vec<u8>)>,
    /// How many of the new ones have their name.
    placed: usize,
    /// The soft patches' own lock (`softpatch::set_selected_choice`): a choice from a browser waits, and is then made in the
    /// list that came.
    patches: Option<crate::fsutil::FlockGuard>,
}

impl<'a> Swap<'a> {
    fn begin(data_dir: &'a Path, all: bool, keep: &'a [&'a str], new: Vec<(String, Vec<u8>)>) -> Result<Swap<'a>, String> {
        let swap = Swap { data_dir, all, keep, new, placed: 0, patches: None };
        // What a power cut left there: the backup made before that one has it.
        swap.end();
        let on_card = swap.new.iter().try_for_each(|(rel, bytes)| crate::fsutil::write_atomic_bulk(&swap.at("new", rel), bytes).map_err(|e| format!("{rel}: {e}. Nothing was changed.")));
        if on_card.is_err() {
            swap.end();
        }
        on_card.map(|()| swap)
    }

    fn at(&self, which: &str, rel: &str) -> PathBuf {
        self.data_dir.join(SWAP).join(which).join(rel)
    }

    fn stays(&self, name: &str) -> bool {
        self.keep.contains(&name.strip_suffix(".bak").unwrap_or(name))
    }

    /// What there is in `dir` to move: the files, and the settings folders as a whole. Of `cheats/` only the systems' folders, the
    /// downloaded database beside them stays (`downloaded`).
    fn goes(&self, dir: &Path) -> Result<Vec<String>, String> {
        let mut out = Vec::new();
        for name in names(self.all).into_iter().filter(|n| !self.stays(n)) {
            match durable::look(&dir.join(&name)) {
                Ok(None) => {}
                Ok(Some(m)) if m.is_file() => out.push(name),
                Ok(Some(_)) => return Err([name.as_str(), "not a plain file"].join(": ")),
                Err(e) => return Err(format!("{name}: {e}")),
            }
        }
        for d in SETTINGS_DIRS {
            let failed = |e: std::io::Error| format!("{d}: {e}");
            if *d != "cheats" {
                out.extend(durable::look(&dir.join(d)).map_err(failed)?.map(|_| d.to_string()));
                continue;
            }
            let systems = match std::fs::read_dir(dir.join(d)) {
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
                other => other.map_err(failed)?,
            };
            for e in systems {
                let e = e.map_err(failed)?;
                if e.file_type().map_err(failed)?.is_dir() {
                    out.push(format!("{d}/{}", e.file_name().to_string_lossy()));
                }
            }
        }
        Ok(out)
    }

    /// Moves the old files away, and makes sure that they are what was there when the backup was made (`was`).
    fn out(&mut self, was: &Saved) -> Result<(), String> {
        if self.all {
            let until = Instant::now() + BUSY_LIMIT;
            let lock = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(self.data_dir.join("softpatches.lock"));
            let lock = lock.and_then(|file| crate::fsutil::FlockGuard::poll(file, Duration::from_millis(20), || Instant::now() >= until));
            self.patches = Some(lock.map_err(|e| format!("softpatches.lock: {e}. Nothing was changed."))?.ok_or(BUSY)?);
        }
        if !crate::fsutil::settle() {
            return Err(CARD_NOT_ANSWERING.to_string());
        }
        window("old-files-go");
        let moved = self.goes(self.data_dir).and_then(|names| {
            names.iter().try_for_each(|name| {
                let to = self.at("old", name);
                let made = std::fs::create_dir_all(to.parent().expect("under old"));
                match made.and_then(|()| std::fs::rename(self.data_dir.join(name), &to)) {
                    // Gone since: the look below finds that.
                    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
                    other => other.map_err(|e| format!("{name}: {e}")),
                }
            })
        });
        let now = moved.and_then(|()| stamps(&self.data_dir.join(SWAP).join("old"), self.all));
        let mut now = now.map_err(|e| format!("{e}. Nothing was changed."))?;
        for (name, stamp) in now.iter_mut().filter(|(name, _)| self.stays(name)) {
            *stamp = crate::fsutil::stamp(&self.data_dir.join(name));
        }
        let other = |a: &Saved, b: &Saved| a.iter().find(|file| !b.contains(file)).map(|file| file.0.clone());
        match other(&now, was).or_else(|| other(was, &now)) {
            Some(name) => Err(meanwhile(&name)),
            None => Ok(()),
        }
    }

    /// Gives the new files their names. Nothing is replaced by that: what has one of the names by now was saved meanwhile.
    fn put_in(&mut self) -> Result<(), String> {
        window("old-files-gone");
        let mut folders = std::collections::BTreeSet::from([self.data_dir.to_path_buf()]);
        while let Some((rel, _)) = self.new.get(self.placed) {
            let to = self.data_dir.join(rel);
            let made = std::fs::create_dir_all(to.parent().unwrap_or(self.data_dir));
            made.and_then(|()| move_to_free(&self.at("new", rel), &to)).map_err(|e| match e.kind() {
                std::io::ErrorKind::AlreadyExists => meanwhile(rel),
                _ => format!("{rel}: {e}. Nothing was changed."),
            })?;
            folders.extend(Path::new(rel).ancestors().skip(1).map(|p| self.data_dir.join(p)));
            self.placed += 1;
        }
        for dir in folders.iter().rev() {
            crate::fsutil::sync_dir_checked(dir).map_err(|e| format!("{}: {e}. Nothing was changed.", dir.display()))?;
        }
        window("new-files-in");
        for (name, stamp) in stamps(self.data_dir, self.all).map_err(|e| format!("{e}. Nothing was changed."))?.into_iter().filter(|(name, _)| !self.stays(name)) {
            let new = self.new.iter().find(|(rel, _)| *rel == name).map(|(_, bytes)| bytes);
            if stamp.is_some() && !new.is_some_and(|new| std::fs::read(self.data_dir.join(&name)).is_ok_and(|now| now == *new)) {
                return Err(meanwhile(&name));
            }
        }
        Ok(())
    }

    /// Everything as it was. Only what was saved under one of the names meanwhile stays: nothing else has it, and the file from
    /// before it is in the backup. An error: the rest of the old files is there too.
    fn back(self) -> Result<(), String> {
        for (rel, new) in &self.new[..self.placed] {
            let path = self.data_dir.join(rel);
            if std::fs::read(&path).is_ok_and(|now| now == *new) {
                std::fs::remove_file(&path).map_err(|e| format!("{rel}: {e}"))?;
                // The folders made for it; one with anything in it stays.
                let folders = Path::new(rel).ancestors().skip(1).filter(|p| !p.as_os_str().is_empty());
                folders.take_while(|p| std::fs::remove_dir(self.data_dir.join(p)).is_ok()).for_each(drop);
            }
        }
        for name in self.goes(&self.data_dir.join(SWAP).join("old"))? {
            move_back(&self.at("old", &name), &self.data_dir.join(&name)).map_err(|e| format!("{name}: {e}"))?;
        }
        crate::fsutil::sync_dir(self.data_dir);
        self.end();
        Ok(())
    }

    /// The folder goes, with what is left in it.
    fn end(&self) {
        match std::fs::remove_dir_all(self.data_dir.join(SWAP)) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => eprintln!("backup: {SWAP} stays: {e}"),
            _ => {}
        }
    }
}

/// Renames `from` to `to` where nothing is; `AlreadyExists` when something is. A file system that can't do that in one step (some
/// exFAT drivers) is asked first.
fn move_to_free(from: &Path, to: &Path) -> std::io::Result<()> {
    match crate::fsutil::rename_no_replace(from, to) {
        Err(e) if e.kind() == std::io::ErrorKind::Unsupported => match durable::look(to)? {
            None => std::fs::rename(from, to),
            Some(_) => Err(std::io::ErrorKind::AlreadyExists.into()),
        },
        other => other,
    }
}

/// [`move_to_free`], and where a folder is there already the same for each thing in it. A file that is there stays.
fn move_back(from: &Path, to: &Path) -> std::io::Result<()> {
    match move_to_free(from, to) {
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        other => return other,
    }
    if from.is_dir() && to.is_dir() {
        for e in std::fs::read_dir(from)? {
            let name = e?.file_name();
            move_back(&from.join(&name), &to.join(&name))?;
        }
        crate::fsutil::sync_dir(to);
    }
    Ok(())
}

/// Tests: what happens on this thread at a step of [`Swap`].
#[cfg(test)]
pub(crate) mod at_step {
    type Act = Box<dyn FnOnce()>;
    thread_local! {
        static NEXT: std::cell::RefCell<Option<(&'static str, Act)>> = const { std::cell::RefCell::new(None) };
    }

    pub fn once(step: &'static str, act: impl FnOnce() + 'static) {
        NEXT.set(Some((step, Box::new(act))));
    }

    /// Whether what [`once`] was given is still to come.
    pub fn waiting() -> bool {
        NEXT.with_borrow(Option::is_some)
    }

    pub(super) fn reached(step: &str) {
        if NEXT.with_borrow(|n| n.as_ref().is_some_and(|n| n.0 == step)) {
            NEXT.take().expect("looked").1();
        }
    }
}

#[cfg(test)]
use at_step::reached as window;

#[cfg(not(test))]
fn window(_: &str) {}

/// pocket-ui's settings back to how they start, after a backup (`Reason::BeforeReset`): the look, sounds, haptics,
/// LEDs, sleep, performance, Curator and every console's and game's Options. Kept: the library's notes, Sync and
/// Tailscale, the accounts, what the Store installed, and the first start counted as done (with the update and store
/// addresses), so the Pocket opens on Home and not on the welcome. Returns the backup.
///
/// The two files a start can't do without are never moved away, only written over: a power cut never leaves the Pocket without
/// them, and a card that refuses one leaves the settings as they were, and says so. That needs what the four names (each file
/// and its `.bak`) held before: one that can't be read, or is no plain file, stops the reset before its first write. What stays
/// of the settings comes from those same bytes (`settings_held`). And it needs the backup to hold those of the two files
/// themselves: one the card gave no answer about while the backup was made is not in it.
pub fn reset(data_dir: &Path, root: &Path, now: u64, app: &str) -> Result<Backup, String> {
    reset_with(data_dir, root, now, app, || ())
}

/// [`reset`], with `kept` as in [`restore_with`].
pub fn reset_with(data_dir: &Path, root: &Path, now: u64, app: &str, kept: impl Fn()) -> Result<Backup, String> {
    let _writing = writing(data_dir, BUSY_LIMIT).ok_or(BUSY)?;
    // Until this returns no sync reads the smart shelves, which may all go back.
    let _shelves = crate::curator::store::writing(data_dir).map_err(|e| format!("{e}. Nothing was changed."))?;
    let was = saved(data_dir, false)?;
    let backup = create(data_dir, root, Reason::BeforeReset, now, app)?;
    kept();
    let mut swap = Swap::begin(data_dir, false, &[crate::curator::prefs::FILE, crate::settings::FILE], Vec::new())?;
    if let Err(why) = swap.out(&was).and_then(|()| start_settings(data_dir, &backup)) {
        return Err(swap.back().map_or_else(
            |e| {
                eprintln!("reset: {e}");
                PARTLY_RESET.to_string()
            },
            |()| why,
        ));
    }
    swap.end();
    Ok(backup)
}

/// The two files a reset writes over, `backup` being the way back.
fn start_settings(data_dir: &Path, backup: &Backup) -> Result<(), String> {
    // Curator's start settings in a file of their own: without one, a Pocket past its first start counts as set up by an
    // older version and keeps that one's (`Prefs::load`).
    use crate::curator::prefs;
    let hold = |p: PathBuf| match crate::fsutil::read_to_put_back(&p) {
        Ok(was) => Ok((p, was)),
        Err(e) => {
            eprintln!("reset: {} can't be kept for putting it back: {e}", p.display());
            Err(NOT_RESET.to_string())
        }
    };
    let held = |file: &str| {
        let path = data_dir.join(file);
        [path.clone(), crate::fsutil::backup_path(&path)].into_iter().map(hold).collect::<Result<Vec<_>, String>>()
    };
    let put_back = |(path, was): &(PathBuf, Option<Vec<u8>>)| match was {
        Some(bytes) => crate::fsutil::write_atomic(path, bytes).is_ok(),
        None => !std::fs::remove_file(path).is_err_and(|e| e.kind() != std::io::ErrorKind::NotFound),
    };
    let curator = held(prefs::FILE)?;
    let settings = held(crate::settings::FILE)?;
    for (file, held) in [(prefs::FILE, &curator), (crate::settings::FILE, &settings)] {
        if let Some((_, Some(was))) = held.first() {
            // A damaged one lies beside its copy ([`way_back`]).
            if ![file.to_string(), format!("{file}.damaged")].iter().any(|name| std::fs::read(backup.dir.join(name)).is_ok_and(|b| b == *was)) {
                eprintln!("reset: the backup doesn't hold {file} as it is; nothing was reset");
                return Err(NOT_RESET.into());
            }
        }
    }
    let old = settings_held(&settings)?;
    // Without a word about it Library data would take the smart shelves for deleted, on every device. Not saved like an edit
    // (`Prefs::save`): what a damaged file held is in `curator` here, to put back.
    let file = data_dir.join(prefs::FILE);
    let note = hold(crate::list_guard::note_path(&file))?;
    if let Err(e) = crate::list_guard::begin_empty(&file).and_then(|()| crate::fsutil::write_json(&file, &prefs::Prefs::default())) {
        eprintln!("reset: {}: {e}", file.display());
        put_back(&note);
        return Err(NOT_RESET.into());
    }
    // The version whose new cards were seen stays, so a reset never brings "New in this version" back (`features`).
    let settings = crate::settings::Settings { onboarded: true, update_url: old.update_url, store_url: old.store_url, seen_version: old.seen_version, ..Default::default() };
    // Also after a start that couldn't read them, when nothing else may save settings (`Settings::load`).
    if !settings.replace(data_dir) {
        // Each of them, also when the one before it fails.
        let back: Vec<bool> = curator.iter().map(put_back).collect();
        // The note last, and only once curator.json itself is as it was: while the empty one is there, that its shelves are gone is
        // no removal, also after a restart.
        let as_it_was = back[0] && put_back(&note);
        return Err(if as_it_was && back[1] { NOT_RESET } else { PARTLY_RESET }.into());
    }
    Ok(())
}

/// The settings in the bytes a reset holds of settings.json and its `.bak` (in this order): the first that can be read as
/// settings. Never from a read of its own: one the card refuses only once would give the start settings, and the reset would
/// write them over the only good copy. With neither usable, a `.bak` that is there stops the reset: it may hold the addresses
/// that stay. Without one there is nothing to lose, the backup has the damaged settings.json.
fn settings_held(held: &[(PathBuf, Option<Vec<u8>>)]) -> Result<crate::settings::Settings, String> {
    if let Some(settings) = held.iter().find_map(|(_, was)| serde_json::from_slice(was.as_deref()?).ok()) {
        return Ok(settings);
    }
    match held.last() {
        Some((copy, Some(_))) => {
            eprintln!("reset: neither settings.json nor {} can be read as settings", copy.display());
            Err(NOT_RESET.to_string())
        }
        _ => Ok(crate::settings::Settings::default()),
    }
}

/// A reset that couldn't write its first settings (the log says which file), with everything as it was.
const NOT_RESET: &str = "The settings could not be reset. Check for free space. Nothing was changed.";

/// A reset that stopped between its steps: its backup is the way back.
const PARTLY_RESET: &str = "Not all settings could be reset. The backup “Before reset” in this list has them as they were.";

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    fn dirs(name: &str) -> (TestDir, PathBuf, PathBuf) {
        let d = TestDir::new(&format!("backup-{name}"));
        let (data, root) = (d.join("data"), d.join("backups"));
        std::fs::create_dir_all(&data).unwrap();
        (d, data, root)
    }

    fn write(dir: &Path, rel: &str, text: &str) {
        let p = dir.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(p, text).unwrap();
    }

    const GAME: &str = "/roms/gb/Tetris.gb";
    const NO_NOTES: &str = r#"{"version": 2, "games": {}}"#;
    const NOTES: &str = r#"{"version": 2, "games": {"/roms/gb/Tetris.gb": {"status": "playing", "note": "level 9", "secs": 5400}}}"#;

    /// A data folder as on the device: settings, notes, and things that are never backed up.
    fn device(data: &Path) {
        write(data, "settings.json", r#"{"onboarded": true, "appearance": "light", "store_url": "file:///s/catalog.json"}"#);
        write(data, "leds.json", "{}");
        write(data, "library.json", NO_NOTES);
        write(data, "sync.json", "{}");
        write(data, "game-settings/gba/Game.json", "{}");
        write(data, "core-options/gba.json", "{}");
        write(data, "retroachievements.json", "token");
        write(data, "share/password", "secret");
        write(data, "store/installed.json", "{}");
        write(data, "restore.json", "{}");
        write(data, "covers/gba/Game.png", "png");
    }

    #[test]
    fn only_pocket_uis_own_names_are_allowed() {
        for ok in ["settings.json", "library.json", "sync.json", "game-settings/gba/Game.json", "core-options/gba.json", "cheats/gba/x.json"] {
            assert!(allowed(ok), "{ok}");
        }
        for bad in ["", "/etc/passwd", "../settings.json", "game-settings/../../x", "retroachievements.json", "share/password", "store/installed.json", "restore.json", "covers/a.png", "settings.json/x", "./settings.json"] {
            assert!(!allowed(bad), "{bad}");
        }
    }

    #[test]
    fn a_backup_holds_settings_and_notes_but_no_secrets_or_store_files() {
        let (_dir, data, root) = dirs("create");
        device(&data);
        std::os::unix::fs::symlink("/etc/passwd", data.join("game-settings/link.json")).unwrap();
        let b = create(&data, &root, Reason::Manual, 1_792_744_800, "1.2.3").unwrap();
        assert_eq!(b.manifest.files, ["core-options/gba.json", "game-settings/gba/Game.json", "leds.json", "library.json", "settings.json", "sync.json"]);
        assert!(b.dir.file_name().unwrap().to_string_lossy().starts_with("2026-10-"), "{}", b.dir.display());
        assert!(!b.dir.join("share").exists() && !b.dir.join("retroachievements.json").exists());
        let mut held: Vec<String> = std::fs::read_dir(&b.dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
        held.sort();
        assert_eq!(held, ["backup.json", "core-options", "game-settings", "leds.json", "library.json", "settings.json", "sync.json"], "nothing else in the folder");
        let listed = list(&root);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].manifest.reason, Reason::Manual);
        assert!(listed[0].bytes > 0);
        // A second one in the same minute gets a folder of its own.
        let b2 = create(&data, &root, Reason::Manual, 1_792_744_800, "1.2.3").unwrap();
        assert_ne!(b.dir, b2.dir);
        assert_eq!(list(&root).len(), 2);
    }

    /// The smart shelves with exclusions: a backup has them, a restore of one brings them back also when they were deleted since, and
    /// one from before there were any leaves those of today alone. A restore that is refused changes none, a reset takes them away.
    #[test]
    fn shelves_with_exclusions_come_back_and_an_older_backup_leaves_them() {
        use crate::curator::{lens::Lens, prefs::Prefs, store};
        let (_dir, data, root) = dirs("not-shelves");
        device(&data);
        let edit = |change: &dyn Fn(&mut Prefs)| Prefs::load(&data).edit(&data, |p| change(p)).unwrap();
        let shown = || Prefs::load(&data).shelves.into_iter().map(|s| (s.name, s.lens.excludes())).collect::<Vec<_>>();
        let not: Lens = serde_json::from_str(r#"{"picks":{},"exclude":{"family":["sports"]}}"#).unwrap();
        edit(&|p| { p.add_shelf("Racing", Lens::default()); });
        let older = create(&data, &root, Reason::Manual, 1_792_744_800, "1.0.2").unwrap();
        assert!(!older.manifest.files.iter().any(|f| f == store::FILE));
        edit(&|p| { p.add_shelf("Calm", not.clone()); });
        let with = create(&data, &root, Reason::Manual, 1_792_744_900, "1.1.0").unwrap();
        let all = vec![("Racing".to_string(), false), ("Calm".to_string(), true)];
        assert_eq!(shown(), all);

        restore(&data, &older.dir, &root, 1_792_745_000, "1.1.0").unwrap();
        assert_eq!(shown(), all, "a backup without them says nothing about them");
        edit(&|p| p.shelves.clear());
        let gone = Prefs::load(&data).store.lenses().gone.clone();
        assert!(!gone.is_empty());
        crate::fsutil::card_full_after(Some((&data.join(SWAP).join("new").join("settings.json"), 0)));
        assert!(restore(&data, &with.dir, &root, 1_792_745_100, "1.1.0").is_err());
        crate::fsutil::card_full_after(None);
        assert_eq!(shown(), []);
        restore(&data, &with.dir, &root, 1_792_745_200, "1.1.0").unwrap();
        assert_eq!(shown(), all);
        let back = Prefs::load(&data).store.lenses().clone();
        assert!(back.gone.is_superset(&gone) && !back.live.keys().any(|tag| gone.contains(tag)), "no sync takes them away again");

        reset(&data, &root, 1_792_745_300, "1.1.0").unwrap();
        assert_eq!(shown(), []);
    }

    /// Android keeps its downloaded cheat database in `cheats/` beside the per-game switches: a backup holds the switches
    /// only (never 30 MB of download), a restore can't write the database, and a reset keeps it while the switches go.
    #[test]
    fn the_downloaded_cheat_database_is_no_setting() {
        let (_dir, data, root) = dirs("cheat-db");
        device(&data);
        write(&data, "cheats/gba/Game.json", r#"{"on": ["Lives"]}"#);
        write(&data, "cheats/cht.pack", "PUICHT01");
        write(&data, "cheats/download.json", "{}");
        write(&data, "cheats/.cheats-0000000000000000000000000000000000000000000000000000000000000000.part", "part");
        let names: Vec<String> = way_back(&data, Reason::Manual, None).unwrap().files.into_keys().collect();
        assert!(names.contains(&"cheats/gba/Game.json".to_string()), "{names:?}");
        assert!(!names.iter().any(|n| n.starts_with("cheats/") && !n.starts_with("cheats/gba/")), "{names:?}");
        for bad in ["cheats/cht.pack", "cheats/download.json", "cheats/.legacy.part"] {
            assert!(!allowed(bad), "{bad}");
        }
        let b = reset(&data, &root, 1_792_744_800, "1.2.3").unwrap();
        assert!(b.dir.join("cheats/gba/Game.json").exists() && !b.dir.join("cheats/cht.pack").exists());
        assert!(!data.join("cheats/gba").exists(), "the switches go back to off");
        assert_eq!(std::fs::read_to_string(data.join("cheats/cht.pack")).unwrap(), "PUICHT01", "the download stays");
        assert!(data.join("cheats/download.json").exists());
    }

    #[test]
    fn reset_backs_up_first_and_keeps_notes_services_and_the_first_start() {
        let (_dir, data, root) = dirs("reset");
        device(&data);
        write(&data, "settings.json", r#"{"onboarded": true, "appearance": "light", "store_url": "file:///s/catalog.json", "seen_version": "0.3.0", "frames": "every"}"#);
        write(&data, "settings.json.bak", r#"{"appearance": "light"}"#);
        let b = reset(&data, &root, 1_792_744_800, "1.2.3").unwrap();
        assert_eq!(b.manifest.reason, Reason::BeforeReset);
        assert!(b.dir.join("settings.json").exists() && b.dir.join("game-settings/gba/Game.json").exists());
        let s = crate::settings::Settings::load(&data);
        assert!(s.onboarded, "Home, not the welcome");
        assert_eq!(s.appearance, crate::settings::Appearance::Dark);
        assert_eq!(s.store_url.as_deref(), Some("file:///s/catalog.json"), "the store address stays");
        assert_eq!(s.seen_version.as_deref(), Some("0.3.0"), "the new cards seen stay seen");
        assert_eq!(s.frames, crate::settings::Frames::Off, "Screen frames goes back to its start");
        assert_eq!(crate::curator::prefs::Prefs::load(&data), crate::curator::prefs::Prefs::default(), "Curator too, not an older version's start");
        assert!(!std::fs::read_to_string(data.join("settings.json.bak")).unwrap_or_default().contains("light"), "no way back to the old one through its .bak");
        assert!(!data.join("leds.json").exists() && !data.join("game-settings").exists() && !data.join("core-options").exists());
        for kept in ["library.json", "sync.json", "retroachievements.json", "share/password", "store/installed.json", "covers/gba/Game.png"] {
            assert!(data.join(kept).exists(), "{kept} stays");
        }
    }

    /// Every file below `dir` with what is in it.
    fn on_disk(dir: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
        let mut all = std::collections::BTreeMap::new();
        let mut open = vec![dir.to_path_buf()];
        while let Some(d) = open.pop() {
            for e in std::fs::read_dir(d).unwrap().flatten() {
                if e.path().is_dir() {
                    open.push(e.path());
                } else {
                    all.insert(e.path(), std::fs::read(e.path()).unwrap());
                }
            }
        }
        all
    }

    /// A reset the card refuses, at its first file, at its second, or because something else has the first one's name:
    /// it says so (the page stays, `backup_page`), every settings file is as it was, and a next try works.
    #[test]
    fn a_reset_the_card_refuses_changes_nothing_and_says_so() {
        for (case, old_curator) in [("first", true), ("second", true), ("second", false), ("folder", false)] {
            let (_dir, data, root) = dirs(&format!("reset-refused-{case}-{old_curator}"));
            device(&data);
            write(&data, "settings.json.bak", r#"{"appearance": "light"}"#);
            if old_curator {
                write(&data, "curator.json", r#"{"lens":false,"echoes":true}"#);
                write(&data, "curator.json.bak", r#"{"lens":true,"echoes":true}"#);
            }
            let refused = match case {
                "first" => Some(data.join("curator.json")),
                "second" => Some(data.join("settings.json")),
                _ => {
                    write(&data, "curator.json/note", "mine");
                    None
                }
            };
            let was = on_disk(&data);
            if let Some(file) = &refused {
                crate::fsutil::card_refuses(file, libc::ENOSPC);
            }
            let said = reset(&data, &root, 1_792_744_800, "1.2.3").map(|_| ());
            if let Some(file) = &refused {
                crate::fsutil::card_works_again(file);
            }
            assert_eq!(said, Err(NOT_RESET.to_string()), "{case}");
            assert_eq!(on_disk(&data), was, "{case}, Curator's file {old_curator}: as it was");
            assert_eq!(crate::settings::Settings::load(&data).appearance, crate::settings::Appearance::Light, "{case}");
            if case == "folder" {
                std::fs::remove_dir_all(data.join("curator.json")).unwrap();
            }
            reset(&data, &root, 1_792_748_400, "1.2.3").unwrap();
            assert_eq!(crate::curator::prefs::Prefs::load(&data), crate::curator::prefs::Prefs::default(), "{case}: the next try");
            let s = crate::settings::Settings::load(&data);
            assert!(s.onboarded && s.appearance == crate::settings::Appearance::Dark, "{case}: the next try");
            assert!(!data.join("leds.json").exists() && !data.join("game-settings").exists(), "{case}: the next try");
        }
    }

    /// Every entry of `dir` itself: what kind it is, and what is in it or where it leads.
    fn entries(dir: &Path) -> std::collections::BTreeMap<String, String> {
        std::fs::read_dir(dir)
            .unwrap()
            .flatten()
            .map(|e| {
                let (path, kind) = (e.path(), e.file_type().unwrap());
                let what = if kind.is_symlink() {
                    format!("link to {}", std::fs::read_link(&path).unwrap().display())
                } else if kind.is_dir() {
                    format!("folder with {:?}", entries(&path))
                } else {
                    format!("file: {}", String::from_utf8_lossy(&std::fs::read(&path).unwrap()))
                };
                (e.file_name().to_string_lossy().into_owned(), what)
            })
            .collect()
    }

    /// A file or its `.bak` that a reset couldn't put back as it was (a read the card refuses, a folder, a link that leads
    /// nowhere or to a file): it stops before its first write, also on a card that would then refuse settings.json. With a
    /// damaged curator.json its `.bak` holds the only smart shelves, and the backup has none of them.
    #[test]
    fn a_reset_that_could_not_put_a_file_back_changes_nothing() {
        let shelves = r#"{"shelves":[{"name":"RPGs","lens":{},"pinned":true}]}"#;
        for name in ["curator.json", "curator.json.bak", "settings.json", "settings.json.bak"] {
            for case in ["unreadable", "folder", "dead-link", "link"] {
                for refused in [true, false] {
                    let (_dir, data, root) = dirs(&format!("reset-kept-{name}-{case}-{refused}"));
                    device(&data);
                    write(&data, "settings.json.bak", r#"{"onboarded": true, "appearance": "light"}"#);
                    write(&data, "curator.json", r#"{"shelves":"#);
                    write(&data, "curator.json.bak", shelves);
                    write(&data, "elsewhere.json", shelves);
                    let path = data.join(name);
                    if case != "unreadable" {
                        std::fs::remove_file(&path).unwrap();
                    }
                    match case {
                        "unreadable" => crate::fsutil::card_cant_read(Some(&path)),
                        "folder" => std::fs::create_dir(&path).unwrap(),
                        "dead-link" => std::os::unix::fs::symlink("gone.json", &path).unwrap(),
                        _ => std::os::unix::fs::symlink("elsewhere.json", &path).unwrap(),
                    }
                    let was = entries(&data);
                    let settings = data.join("settings.json");
                    if refused {
                        crate::fsutil::card_refuses(&settings, libc::ENOSPC);
                    }
                    let said = reset(&data, &root, 1_792_744_800, "1.2.3").map(|_| ());
                    crate::fsutil::card_works_again(&settings);
                    crate::fsutil::card_cant_read(None);
                    let at = format!("{name}, {case}, settings.json refused {refused}");
                    assert_eq!(entries(&data), was, "{at}: as it was");
                    assert_eq!(said, Err(NOT_RESET.to_string()), "{at}");
                }
            }
        }
    }

    const ADDRESSES: &str = r#"{"onboarded": true, "appearance": "light", "store_url": "file:///s/catalog.json", "update_url": "file:///u/feed.json", "seen_version": "0.3.0"}"#;

    /// What a reset kept in the settings file `name`: the addresses of `ADDRESSES`, with everything else at its start.
    fn kept_addresses(data: &Path, name: &str) -> bool {
        let Ok(s) = serde_json::from_slice::<crate::settings::Settings>(&std::fs::read(data.join(name)).unwrap()) else { return false };
        s.onboarded
            && s.appearance == crate::settings::Appearance::Dark
            && s.store_url.as_deref() == Some("file:///s/catalog.json")
            && s.update_url.as_deref() == Some("file:///u/feed.json")
            && s.seen_version.as_deref() == Some("0.3.0")
    }

    /// The card refuses one read of one of the four files, the first, second or third of it, and answers again: the reset
    /// either stops with all four as they were, or goes through with the store and update addresses kept in settings.json and
    /// its `.bak`. Both with settings.json cut off (its `.bak` holds the only addresses) and with an older `.bak` beside a
    /// good settings.json.
    #[test]
    fn a_read_the_card_refuses_once_never_costs_the_addresses() {
        let old_copy = r#"{"onboarded": true, "store_url": "file:///old/catalog.json"}"#;
        let four = ["curator.json", "curator.json.bak", "settings.json", "settings.json.bak"];
        let mut wrong = Vec::new();
        for (case, settings, copy) in [("cut off", &ADDRESSES[..60], ADDRESSES), ("older copy", ADDRESSES, old_copy)] {
            for name in four {
                let mut stopped = 0;
                for nth in 0..=3 {
                    let (_dir, data, root) = dirs(&format!("reset-once-{case}-{name}-{nth}"));
                    device(&data);
                    write(&data, "settings.json", settings);
                    write(&data, "settings.json.bak", copy);
                    write(&data, "curator.json", r#"{"shelves":"#);
                    write(&data, "curator.json.bak", r#"{"shelves":[{"name":"RPGs","lens":{},"pinned":true}]}"#);
                    let was = entries(&data);
                    let path = data.join(name);
                    crate::fsutil::card_cant_read_once(Some((&path, nth)));
                    let said = reset(&data, &root, 1_792_744_800, "1.2.3").map(|_| ());
                    crate::fsutil::card_cant_read_once(None);
                    let whole = |data: &Path| {
                        kept_addresses(data, "settings.json")
                            && kept_addresses(data, "settings.json.bak")
                            && ["curator.json", "curator.json.bak"].iter().all(|f| {
                                serde_json::from_slice::<crate::curator::prefs::Prefs>(&std::fs::read(data.join(f)).unwrap()).ok() == Some(Default::default())
                            })
                    };
                    let right = match &said {
                        Ok(()) => whole(&data),
                        Err(e) => {
                            stopped += 1;
                            // As it was, and the next try, with a card that answers, goes through.
                            nth > 0 && e == NOT_RESET && entries(&data) == was && reset(&data, &root, 1_792_748_400, "1.2.3").is_ok() && whole(&data)
                        }
                    };
                    if !right {
                        wrong.push(format!("{case}: read {nth} of {name} refused, said {said:?}, settings.json.bak: {}", entries(&data)["settings.json.bak"]));
                    }
                }
                assert!(stopped > 0 || !wrong.is_empty(), "{case}, {name}: no read of it was refused");
            }
        }
        assert!(wrong.is_empty(), "{} wrong:\n{}", wrong.len(), wrong.join("\n"));
    }

    /// Which settings.json and `.bak` a reset takes the addresses from, and when it stops: only with a `.bak` that is there
    /// while neither can be read as settings. Without a `.bak` a damaged settings.json is reset, and the backup has it.
    #[test]
    fn a_reset_takes_the_first_good_settings_and_never_writes_over_an_unclear_copy() {
        let cut = &ADDRESSES[..60];
        let other = r#"{"onboarded": true, "store_url": "file:///old/catalog.json"}"#;
        for (settings, copy, kept) in [
            (Some(ADDRESSES), None, Some(true)),
            (Some(ADDRESSES), Some(other), Some(true)),
            (Some(ADDRESSES), Some(cut), Some(true)),
            (Some(cut), Some(ADDRESSES), Some(true)),
            (Some(""), Some(ADDRESSES), Some(true)),
            (None, Some(ADDRESSES), Some(true)),
            (Some(cut), None, Some(false)),
            (None, None, Some(false)),
            (Some(cut), Some(cut), None),
            (None, Some(cut), None),
        ] {
            let (_dir, data, root) = dirs("reset-which");
            device(&data);
            std::fs::remove_file(data.join("settings.json")).unwrap();
            for (name, text) in [("settings.json", settings), ("settings.json.bak", copy)] {
                if let Some(text) = text {
                    write(&data, name, text);
                }
            }
            let was = entries(&data);
            let said = reset(&data, &root, 1_792_744_800, "1.2.3");
            let at = format!("settings.json {settings:?}, copy {copy:?}");
            match kept {
                None => {
                    assert_eq!(said.map(|_| ()), Err(NOT_RESET.to_string()), "{at}");
                    assert_eq!(entries(&data), was, "{at}: as it was");
                }
                Some(kept) => {
                    let backup = said.unwrap_or_else(|e| panic!("{at}: {e}"));
                    for name in ["settings.json", "settings.json.bak"] {
                        assert_eq!(kept_addresses(&data, name), kept, "{at}: {name}");
                    }
                    // What pocket-ui read until now, and a damaged file beside it.
                    let held = |name: &str| std::fs::read_to_string(backup.dir.join(name)).ok();
                    let from_copy = settings.is_some_and(|s| s != ADDRESSES) && copy == Some(ADDRESSES);
                    assert_eq!(held("settings.json").as_deref(), if from_copy { copy } else { settings }, "{at}: the backup");
                    assert_eq!(held("settings.json.damaged").as_deref(), settings.filter(|_| from_copy), "{at}: the backup");
                    assert!(crate::settings::Settings::load(&data).onboarded, "{at}");
                }
            }
        }
    }

    /// The card refuses settings.json while curator.json is damaged: both of its files come back as they were, the good copy
    /// with the smart shelves too. A copy that wasn't there, and that the card refused as well, is no trouble.
    #[test]
    fn a_refused_reset_keeps_the_only_good_copy_of_the_smart_shelves() {
        for with_copy in [true, false] {
            let (_dir, data, root) = dirs(&format!("reset-good-copy-{with_copy}"));
            device(&data);
            write(&data, "curator.json", r#"{"shelves":"#);
            if with_copy {
                write(&data, "curator.json.bak", r#"{"shelves":[{"name":"RPGs","lens":{},"pinned":true}]}"#);
            }
            let was = entries(&data);
            let settings = data.join("settings.json");
            let copy = data.join("curator.json.bak");
            crate::fsutil::card_refuses(&settings, libc::ENOSPC);
            if !with_copy {
                crate::fsutil::card_refuses(&copy, libc::ENOSPC);
            }
            let said = reset(&data, &root, 1_792_744_800, "1.2.3").map(|_| ());
            crate::fsutil::card_works_again(&settings);
            crate::fsutil::card_works_again(&copy);
            assert_eq!(entries(&data), was, "copy {with_copy}: as it was");
            assert_eq!(said, Err(NOT_RESET.to_string()), "copy {with_copy}");
            assert_eq!(crate::curator::prefs::Prefs::load(&data).shelves.len(), usize::from(with_copy));
        }
    }

    /// Something that is no file has a setting's name: no backup can hold it, so the reset stops before its first change.
    #[test]
    fn a_reset_stops_at_what_no_backup_can_hold() {
        let (_dir, data, root) = dirs("reset-no-file");
        device(&data);
        std::fs::remove_file(data.join("leds.json")).unwrap();
        for name in ["leds.json", "leds.json.bak"] {
            write(&data, &format!("{name}/note"), "mine");
            let was = entries(&data);
            assert!(reset(&data, &root, 1_792_744_800, "1.2.3").unwrap_err().ends_with("Nothing was changed."), "{name}");
            assert_eq!(entries(&data), was, "{name}");
            std::fs::remove_dir_all(data.join(name)).unwrap();
        }
        reset(&data, &root, 1_792_744_800, "1.2.3").unwrap();
    }

    /// The card writer still has a list waiting (a card that stopped answering): before the bounded settle a backup or
    /// restore waited for good; with it, a restore went on and the waiting list could later land over the restored one.
    /// Now neither starts: nothing changes, and it says so.
    #[test]
    fn a_restore_waits_for_no_stuck_card_writer_and_changes_nothing() {
        let (_dir, data, root) = dirs("stuck-writer");
        device(&data);
        let b = create(&data, &root, Reason::Manual, 1_792_744_800, "1.2.3").unwrap();
        write(&data, "settings.json", r#"{"onboarded": true}"#);
        let recents = data.join("recents.json");
        crate::fsutil::slow_write_of(&recents, std::time::Duration::from_millis(1500));
        crate::fsutil::write_json_soon(&recents, &[1]);
        crate::fsutil::settle_limit_on_this_thread(Some(std::time::Duration::from_millis(200)));
        let refused = restore(&data, &b.dir, &root, 1_792_748_400, "1.2.4");
        crate::fsutil::settle_limit_on_this_thread(None);
        assert_eq!(refused.map(|_| ()), Err(CARD_NOT_ANSWERING.to_string()));
        assert_eq!(std::fs::read_to_string(data.join("settings.json")).unwrap(), r#"{"onboarded": true}"#, "nothing changed");
        assert_eq!(list(&root).len(), 1, "no half backup");
        assert!(crate::fsutil::settle());
    }

    #[test]
    fn restore_puts_everything_back_and_can_be_undone() {
        let (_dir, data, root) = dirs("restore");
        device(&data);
        let b = create(&data, &root, Reason::Manual, 1_792_744_800, "1.2.3").unwrap();
        // Later: other settings, a new per-game file, the notes changed.
        write(&data, "settings.json", r#"{"onboarded": true}"#);
        write(&data, "game-settings/snes/Other.json", "{}");
        write(&data, "library.json", NOTES);
        write(&data, "favorites.json", "[]");
        let before = restore(&data, &b.dir, &root, 1_792_748_400, "1.2.4").unwrap();
        assert_eq!(before.manifest.reason, Reason::BeforeRestore);
        assert!(std::fs::read_to_string(data.join("settings.json")).unwrap().contains("light"));
        assert_eq!(std::fs::read_to_string(data.join("library.json")).unwrap(), NO_NOTES);
        assert!(!data.join("game-settings/snes/Other.json").exists() && !data.join("favorites.json").exists(), "as it was then");
        assert!(data.join("retroachievements.json").exists() && data.join("store/installed.json").exists(), "never touched");
        assert!(before.dir.join("favorites.json").exists(), "the state before the restore is kept");
        assert_eq!(std::fs::read_to_string(before.dir.join("library.json")).unwrap(), NOTES);
        assert_eq!(list(&root).len(), 2);
    }

    /// The films' places in `data`: path and position.
    fn films(data: &Path) -> Vec<(String, u64)> {
        let view = crate::pocket_media::progress::Store::new(data).look().unwrap();
        view.items.into_iter().map(|i| (i.media.rel, i.pos_ms)).collect()
    }

    fn watch(data: &Path, rel: &str, pos_ms: u64) -> crate::pocket_media::journal::Session {
        use crate::pocket_media::{identity::{Kind, Media}, journal::{Note, Why}, progress::Store};
        let item = Media { kind: Kind::Video, root: "vfat-1A2B3C4D".into(), rel: rel.into(), size: 9, mtime: 0, mark: "m".into() };
        let note = Note { item, pos_ms, dur_ms: 99, done: false, audio: String::new(), sub: String::new(), at: 0 };
        let mut session = Store::new(data).begin(|| false).unwrap();
        assert!(session.store(note, Why::End, std::time::Instant::now()).unwrap().durable);
        session
    }

    /// What the player made of `data`, as a fresh start loads it: the star, the note, the time played and the look.
    fn personal(data: &Path) -> (bool, String, u64, crate::settings::Appearance) {
        crate::settings::next_start(data);
        let tetris = crate::library_meta::LibraryMeta::load(data).get(Path::new(GAME));
        (crate::favorites::Favorites::load(data).contains(Path::new(GAME)), tetris.note, tetris.secs, crate::settings::Settings::load(data).appearance)
    }

    fn all_of_it() -> (bool, String, u64, crate::settings::Appearance) {
        (true, "level 9".into(), 5400, crate::settings::Appearance::Light)
    }

    const PERSONAL: [&str; 3] = ["favorites.json", "library.json", "settings.json"];

    /// A star, a note with its time and another look, saved the way the app saves them, on top of a backup without any of it.
    /// `with_films`: the backup has a film's place, which has moved on since.
    fn a_player(name: &str, with_films: bool) -> (TestDir, PathBuf, PathBuf, Backup) {
        let (d, data, root) = dirs(name);
        write(&data, "settings.json", r#"{"onboarded": true}"#);
        if with_films {
            watch(&data, "A.mkv", 1);
            crate::pocket_media::progress::Store::new(&data).adopt().unwrap();
        }
        let old = create(&data, &root, Reason::Manual, 1_792_744_800, "1.1.0").unwrap();
        if with_films {
            watch(&data, "A.mkv", 5);
        }
        assert!(crate::settings::Settings { onboarded: true, appearance: crate::settings::Appearance::Light, ..Default::default() }.save(&data));
        assert!(crate::favorites::Favorites::load(&data).toggle("gb", "Tetris", Path::new(GAME)).unwrap());
        let mut library = crate::library_meta::LibraryMeta::load(&data);
        library.set_note(Path::new(GAME), "level 9").unwrap();
        assert!(library.note_session(Path::new(GAME), 5400));
        library.set_status(Path::new(GAME), crate::library_meta::Status::Playing).unwrap();
        assert!(crate::fsutil::settle());
        assert_eq!(personal(&data), all_of_it());
        (d, data, root, old)
    }

    /// One bad `name` in place of a good one, whose copy stays good.
    fn damage(data: &Path, name: &str, how: &str) {
        let path = data.join(name);
        let whole = std::fs::read(&path).unwrap();
        assert_eq!(std::fs::read(crate::fsutil::backup_path(&path)).unwrap(), whole, "{name}: its copy is good");
        match how {
            "cut" => std::fs::write(&path, &whole[..whole.len() / 2]).unwrap(),
            "empty" => std::fs::write(&path, "").unwrap(),
            "wrong type" => std::fs::write(&path, "7").unwrap(),
            // Its first field once more: the file's own reader refuses that, and goes to the copy.
            "twice" => {
                let text = String::from_utf8(whole).unwrap();
                let key = text.find('"').unwrap();
                let end = text[key..].find([',', '\n', '}']).map_or(text.len(), |n| key + n);
                let field = if name == "library.json" { r#""games": {}"# } else if name == "curator.json" { r#""shelves": []"# } else { &text[key..end] };
                std::fs::write(&path, format!("{}{field},{}", &text[..key], &text[key..])).unwrap();
            }
            "older copy" => write(data, &format!("{name}.bak"), if name == "favorites.json" { "[]" } else if name == "library.json" { NO_NOTES } else { "{}" }),
            _ => unreachable!("{how}"),
        }
    }

    /// An older backup goes in while pocket-ui lives from last good copies: the backup made before it holds what the player saw,
    /// and putting that back brings the star, the note with its time and the look.
    #[test]
    fn restore_preserves_readable_generation() {
        for with_films in [false, true] {
            for how in ["cut", "empty", "wrong type", "twice", "older copy"] {
                for damaged in [&PERSONAL[..1], &PERSONAL[1..2], &PERSONAL[2..], &PERSONAL[..]] {
                    let at = format!("films {with_films}, {damaged:?} {how}");
                    let (_dir, data, root, old) = a_player("readable", with_films);
                    let saved = PERSONAL.map(|name| std::fs::read(data.join(name)).unwrap());
                    damaged.iter().for_each(|name| damage(&data, name, how));
                    assert_eq!(personal(&data), all_of_it(), "{at}: what the player sees");

                    restore(&data, &old.dir, &root, 1_792_748_400, "1.1.0").unwrap_or_else(|e| panic!("{at}: {e}"));
                    assert_eq!(personal(&data), (false, String::new(), 0, Default::default()), "{at}: the older one is in");
                    assert_eq!(films(&data).first().map(|f| f.1), with_films.then_some(1), "{at}");

                    let before = list(&root).into_iter().find(|b| b.manifest.reason == Reason::BeforeRestore).unwrap_or_else(|| panic!("{at}: no way back"));
                    for (name, bytes) in PERSONAL.iter().zip(&saved) {
                        assert!(std::fs::read(before.dir.join(name)).unwrap() == *bytes, "{at}: {name} in the backup");
                    }
                    assert!(before.manifest.files.iter().all(|f| allowed(f) && !f.ends_with(".bak")), "{at}: {:?}", before.manifest.files);
                    restore(&data, &before.dir, &root, 1_792_752_000, "1.1.0").unwrap_or_else(|e| panic!("{at}: {e}"));
                    assert_eq!(personal(&data), all_of_it(), "{at}: undone");
                    assert_eq!(films(&data).first().map(|f| f.1), with_films.then_some(5), "{at}: undone");
                }
            }
        }
    }

    /// Only the copies are left. The lists are read from theirs; settings that are gone were taken away on purpose, and no way
    /// back brings them to life again.
    #[test]
    fn restore_preserves_readable_generation_of_a_lone_copy() {
        for with_films in [false, true] {
            let (_dir, data, root, old) = a_player("lone-copy", with_films);
            PERSONAL.iter().for_each(|name| std::fs::remove_file(data.join(name)).unwrap());
            let seen = personal(&data);
            assert_eq!(seen, (true, "level 9".into(), 5400, Default::default()));
            let copy = std::fs::read(data.join("settings.json.bak")).unwrap();
            let before = restore(&data, &old.dir, &root, 1_792_748_400, "1.1.0").unwrap();
            assert!(!before.manifest.files.iter().any(|f| f.starts_with("settings.json")), "{:?}", before.manifest.files);
            assert!(std::fs::read(before.dir.join("settings.json.bak")).unwrap() == copy, "not lost either");
            restore(&data, &before.dir, &root, 1_792_752_000, "1.1.0").unwrap();
            assert_eq!(personal(&data), seen, "films {with_films}: undone");
            assert!(!data.join("settings.json").exists() && !data.join("settings.json.bak").exists());
        }
    }

    /// Every file a restore removes or leaves together with its `.bak`: what its reader takes from the copy is in the way back, and what no
    /// reader takes lies beside it. A name without a reader of its own fails here.
    #[test]
    fn restore_preserves_readable_generation_of_every_file_with_a_copy() {
        for file in SETTINGS_FILES.iter().chain(SERVICE_FILES).chain(LIBRARY_FILES) {
            let list = ["favorites.json", "recents.json", "fallback.json", "moonlight-pcs.json"].contains(file);
            let good = match *file {
                "library.json" => NOTES,
                _ if list => "[]",
                "sleep.json" | "leds.json" | "display.json" => "{ }",
                _ => "{}",
            };
            let (spare, reads) = reader(file);
            for (own, copy) in [("{\"cut", good), ("{\"cut", "\"cut"), ("7", good), (good, "{\"cut")] {
                let at = format!("{file}: {own} beside {copy}");
                let (_dir, data, root) = dirs("every-file");
                let old = create(&data, &root, Reason::Manual, 1_792_744_800, "1.1.0").unwrap();
                write(&data, file, own);
                write(&data, &format!("{file}.bak"), copy);
                assert!(reads(good.as_bytes()), "{file}: the sample is what the app saves");
                let before = restore(&data, &old.dir, &root, 1_792_748_400, "1.1.0").unwrap_or_else(|e| panic!("{at}: {e}"));
                let now = [file.to_string(), format!("{file}.bak")].map(|name| std::fs::read_to_string(data.join(name)).ok());
                // A backup without smart shelves with exclusions says nothing about them: those here stay.
                let stay = *file == crate::curator::store::FILE;
                assert_eq!(now, if stay { [Some(own.to_string()), Some(copy.to_string())] } else { [None, None] }, "{at}: what is on the card");
                let kept = |name: String| std::fs::read_to_string(before.dir.join(name)).ok();
                let from_copy = !reads(own.as_bytes()) && spare != Spare::Never && reads(copy.as_bytes());
                assert_eq!(before.manifest.files, [file.to_string()], "{at}");
                assert_eq!(kept(file.to_string()).as_deref(), Some(if from_copy { copy } else { own }), "{at}");
                if from_copy {
                    assert_eq!(kept(format!("{file}.damaged")).as_deref(), Some(own), "{at}");
                } else if !reads(own.as_bytes()) {
                    assert_eq!(kept(format!("{file}.bak")).as_deref(), Some(copy), "{at}");
                }
            }
            let unread = ["haptics.json", "shelf_space.json", "controllers.json", "brick-keys.json", "brick-lights.json"];
            assert!(spare != Spare::Never || unread.contains(file), "{file}: when does its copy count?");
        }
    }

    /// The way back can't be made: a file or the copy it needs gives no answer or is no plain file, or the card takes no backup.
    /// Nothing at all changes, and once the card answers the same restore goes through and can be undone.
    #[test]
    fn restore_preserves_readable_generation_or_changes_nothing() {
        for with_films in [false, true] {
            for name in PERSONAL {
                for case in ["no answer", "no answer for the copy", "a folder", "no room for the backup", "no room for this file"] {
                    let at = format!("films {with_films}, {name}: {case}");
                    let (_dir, data, root, old) = a_player("no-way-back", with_films);
                    if with_films {
                        // What the restore takes over first is no change; so it is done before.
                        crate::pocket_media::progress::Store::new(&data).stopped(|| ()).unwrap().adopt().unwrap();
                    }
                    if case != "no answer" {
                        damage(&data, name, "cut");
                    }
                    let (path, copy) = (data.join(name), data.join(format!("{name}.bak")));
                    let good = std::fs::read(&copy).unwrap();
                    match case {
                        "no answer" => crate::fsutil::card_cant_read(Some(&path)),
                        "no answer for the copy" => crate::fsutil::card_cant_read(Some(&copy)),
                        "a folder" => {
                            std::fs::remove_file(&copy).unwrap();
                            std::fs::create_dir(&copy).unwrap();
                        }
                        "no room for the backup" => crate::fsutil::card_refuses(&root, libc::ENOSPC),
                        _ => crate::fsutil::card_refuses(&root.join(format!(".making-{}", std::process::id())).join(name), libc::ENOSPC),
                    }
                    let settings = |data: &Path| on_disk(data).into_iter().filter(|(p, _)| !p.starts_with(data.join("media"))).collect::<Vec<_>>();
                    let was = settings(&data);
                    let said = restore(&data, &old.dir, &root, 1_792_748_400, "1.1.0").map(|_| ());
                    crate::fsutil::card_cant_read(None);
                    crate::fsutil::card_works_again(&root);
                    crate::fsutil::card_works_again(&root.join(format!(".making-{}", std::process::id())).join(name));
                    assert!(said.as_ref().is_err_and(|e| e.ends_with("Nothing was changed.")), "{at}: {said:?}");
                    assert!(settings(&data) == was, "{at}: something changed");
                    assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1, "{at}: no half backup");
                    assert_eq!(films(&data).first().map(|f| f.1), with_films.then_some(5), "{at}");
                    if case == "a folder" {
                        std::fs::remove_dir(&copy).unwrap();
                        std::fs::write(&copy, &good).unwrap();
                    }
                    let before = restore(&data, &old.dir, &root, 1_792_748_400, "1.1.0").unwrap_or_else(|e| panic!("{at}: {e}"));
                    restore(&data, &before.dir, &root, 1_792_752_000, "1.1.0").unwrap();
                    assert_eq!(personal(&data), all_of_it(), "{at}: undone");
                }
            }
        }
    }

    /// Something is saved after its copy went into the backup made before: in no backup and about to be replaced, it would be
    /// lost. So the restore or the reset stops before its first change, and the next one takes it along.
    #[test]
    fn restore_guard_a_save_after_the_backup_stops_it() {
        let two = "/roms/gb/Kirby.gb";
        for with_films in [false, true] {
            for (name, reset) in [("favorites.json", false), ("settings.json", false), ("settings.json", true), ("game-settings/gb/Tetris.json", false), ("game-settings/gb/Tetris.json", true)] {
                let at = format!("films {with_films}, {name}, reset {reset}");
                let (_dir, data, root, old) = a_player("saved-meanwhile", with_films);
                let go = |now: u64, kept: &dyn Fn()| match reset {
                    true => reset_with(&data, &root, now, "1.1.0", kept),
                    false => restore_with(&data, &old.dir, &root, now, "1.1.0", kept),
                };
                let save = || match name {
                    "favorites.json" => assert!(crate::favorites::Favorites::load(&data).toggle("gb", "Kirby", Path::new(two)).unwrap()),
                    "settings.json" => write(&data, name, r#"{"onboarded": true, "appearance": "light", "mono_audio": true}"#),
                    _ => write(&data, name, "{}"),
                };
                let said = go(1_792_748_400, &save).map(|_| ());
                assert_eq!(said, Err(format!("The backup couldn't be written ({name}: saved again meanwhile). Nothing was changed.")), "{at}");
                assert_eq!(personal(&data), all_of_it(), "{at}: nothing replaced");
                assert_eq!(films(&data).first().map(|f| f.1), with_films.then_some(5), "{at}");
                let now = std::fs::read(data.join(name)).unwrap();
                let before = go(1_792_752_000, &|| ()).unwrap_or_else(|e| panic!("{at}: {e}"));
                assert!(std::fs::read(before.dir.join(name)).unwrap() == now, "{at}: the next one has it");
            }
        }
    }

    /// The card fills up while the older backup goes in: the player's files haven't been touched by then. With room again the same
    /// restore goes through and can be undone.
    #[test]
    fn restore_preserves_readable_generation_through_a_card_that_fills_up() {
        for with_films in [false, true] {
            let (_dir, data, root, old) = a_player("late-refusal", with_films);
            PERSONAL.iter().for_each(|name| damage(&data, name, "cut"));
            let was = PERSONAL.map(|name| std::fs::read(data.join(name)).unwrap());
            crate::fsutil::card_full_after(Some((&data.join(SWAP).join("new/settings.json"), 0)));
            let said = restore(&data, &old.dir, &root, 1_792_748_400, "1.1.0").map(|_| ());
            crate::fsutil::card_full_after(None);
            assert!(said.as_ref().is_err_and(|e| e.ends_with("Nothing was changed.")), "{said:?}");
            assert!(PERSONAL.map(|name| std::fs::read(data.join(name)).unwrap()) == was && !data.join(SWAP).exists());
            assert_eq!((personal(&data), films(&data).first().map(|f| f.1)), (all_of_it(), with_films.then_some(5)));
            let before = restore(&data, &old.dir, &root, 1_792_752_000, "1.1.0").unwrap();
            restore(&data, &before.dir, &root, 1_792_755_600, "1.1.0").unwrap();
            assert_eq!(personal(&data), all_of_it(), "films {with_films}");
        }
    }

    /// pocket-ui ends in the middle, with the old files out and none of the new ones in: the backup made before is in the list and
    /// brings everything back, and nothing of the unfinished one stays.
    #[test]
    fn restore_preserves_readable_generation_through_an_end_in_the_middle() {
        let (_dir, data, root, old) = a_player("cut-off", false);
        PERSONAL.iter().for_each(|name| damage(&data, name, "cut"));
        at_step::once("old-files-gone", || panic!("the power goes"));
        let ended = std::panic::catch_unwind(|| restore(&data, &old.dir, &root, 1_792_748_400, "1.1.0").map(|_| ()));
        assert!(ended.is_err() && !data.join("favorites.json").exists() && data.join(SWAP).exists());
        let before = list(&root).into_iter().find(|b| b.manifest.reason == Reason::BeforeRestore).unwrap();
        restore(&data, &before.dir, &root, 1_792_752_000, "1.1.0").unwrap();
        assert_eq!(personal(&data), all_of_it());
        assert!(!data.join(SWAP).exists());
    }

    /// Reset while pocket-ui lives from last good copies: undoing it brings the look, and the smart shelves, back.
    #[test]
    fn a_reset_can_be_undone_to_what_the_last_good_copies_had() {
        let shelves = |data: &Path| crate::curator::prefs::Prefs::load(data).shelves.len();
        for how in ["cut", "empty", "wrong type", "twice"] {
            for damaged in [&["settings.json"][..], &["curator.json"], &["favorites.json", "library.json"], &["settings.json", "curator.json", "favorites.json", "library.json"]] {
                let at = format!("{damaged:?} {how}");
                let (_dir, data, root, _) = a_player("reset-undo", false);
                for name in ["curator.json", "curator.json.bak"] {
                    write(&data, name, r#"{"shelves":[{"name":"RPGs","lens":{},"pinned":true}]}"#);
                }
                damaged.iter().for_each(|name| damage(&data, name, how));
                assert_eq!((personal(&data), shelves(&data)), (all_of_it(), 1), "{at}: what the player sees");
                let before = reset(&data, &root, 1_792_748_400, "1.1.0").unwrap_or_else(|e| panic!("{at}: {e}"));
                assert_eq!((personal(&data).3, shelves(&data)), (Default::default(), 0), "{at}: reset");
                restore(&data, &before.dir, &root, 1_792_752_000, "1.1.0").unwrap_or_else(|e| panic!("{at}: {e}"));
                assert_eq!((personal(&data), shelves(&data)), (all_of_it(), 1), "{at}: undone");
            }
        }
    }

    /// A backup by hand holds what the player sees as well, and what is no file stays out of it.
    #[test]
    fn a_backup_by_hand_holds_what_the_last_good_copies_have() {
        let (_dir, data, root, _) = a_player("by-hand", false);
        PERSONAL.iter().for_each(|name| damage(&data, name, "cut"));
        std::os::unix::fs::symlink("/etc/passwd", data.join("leds.json")).unwrap();
        let made = create(&data, &root, Reason::Manual, 1_792_748_400, "1.1.0").unwrap();
        assert_eq!(made.manifest.files, PERSONAL);
        for name in names(true) {
            let _ = std::fs::remove_file(data.join(name));
        }
        restore(&data, &made.dir, &root, 1_792_752_000, "1.1.0").unwrap();
        assert_eq!(personal(&data), all_of_it());
    }

    /// `v` as text once for each field in it, however deep: with that field there twice, and with a value of another kind.
    fn spoiled(v: &serde_json::Value) -> Vec<String> {
        use serde_json::Value;
        fn at<'a>(v: &'a mut Value, way: &[String]) -> &'a mut Value {
            way.iter().fold(v, |v, step| match v {
                Value::Array(list) => &mut list[step.parse::<usize>().unwrap()],
                v => &mut v[step.as_str()],
            })
        }
        fn fields(v: &Value, way: &mut Vec<String>, out: &mut Vec<(Vec<String>, String)>) {
            let inside: Vec<(String, &Value)> = match v {
                Value::Object(map) => {
                    out.extend(map.keys().map(|k| (way.clone(), k.clone())));
                    map.iter().map(|(k, v)| (k.clone(), v)).collect()
                }
                Value::Array(list) => list.iter().enumerate().map(|(i, v)| (i.to_string(), v)).collect(),
                _ => return,
            };
            for (step, v) in inside {
                way.push(step);
                fields(v, way, out);
                way.pop();
            }
        }
        let mut all = Vec::new();
        fields(v, &mut Vec::new(), &mut all);
        all.iter().flat_map(|(way, key)| {
            let (mut twice, mut other) = (v.clone(), v.clone());
            let again = at(&mut twice, way)[key.as_str()].clone();
            at(&mut twice, way)["TWICE"] = again;
            at(&mut other, way)[key.as_str()] = serde_json::json!([[7]]);
            [twice.to_string().replace("\"TWICE\"", &format!("\"{key}\"")), other.to_string()]
        }).collect()
    }

    /// Whether a list counts as damaged is the same to a backup and to the list's own reader, for every field it has: once there
    /// twice, once of another kind.
    #[test]
    fn the_way_back_takes_what_the_lists_own_readers_take() {
        use crate::list_guard::Reading;
        let game = r#"{"status":"playing","status_set":true,"note":"n","sessions":1,"secs":9,"stickers":[1],"rating":4,"hidden":true,"unwrapped":true}"#;
        let library = format!(r#"{{"version":2,"games":{{"{GAME}":{game}}},"stickers":[{{"id":1,"name":"Co-op","pinned":true}}],"preferred":{{"Q1":"{GAME}"}},"later":1}}"#);
        let favorites = format!(r#"[{{"system":"gb","name":"Tetris","path":"{GAME}","later":1}}]"#);
        type Read = fn(&Path) -> Reading;
        let own: [(&str, String, Read); 2] =
            [("library.json", library, |d| crate::library_meta::LibraryMeta::load(d).reading()), ("favorites.json", favorites, |d| crate::favorites::Favorites::load(d).reading())];
        for (name, whole, read) in own {
            let (_dir, data, _) = dirs("own-reader");
            let spoiled = spoiled(&serde_json::from_str(&whole).unwrap());
            let (mut good, mut bad) = (0, 0);
            for text in spoiled.iter().chain([&whole]) {
                write(&data, name, text);
                let takes = read(&data) == Reading::Good;
                assert_eq!(reader(name).1(text.as_bytes()), takes, "{name}: {text}");
                *if takes { &mut good } else { &mut bad } += 1;
            }
            assert!(good >= 2 && bad >= 6, "{name}: {good} good, {bad} damaged");
        }
    }

    /// Someone who asks nobody saves a file while the old ones and the new ones change places, at each step of it: what was saved
    /// is there, everything else is as it was, and the next restore has it in its way back.
    #[test]
    fn restore_guard_a_save_while_the_files_change_places_is_never_lost() {
        let two = "/roms/gb/Kirby.gb";
        for with_films in [false, true] {
            for step in ["old-files-go", "old-files-gone", "new-files-in"] {
                for (name, reset) in [("favorites.json", false), ("settings.json", false), ("game-settings/gb/Tetris.json", false), ("leds.json", false), ("leds.json", true), ("game-settings/gb/Tetris.json", true)] {
                    if reset && step != "old-files-go" {
                        continue;
                    }
                    let at = format!("films {with_films}, {name}, reset {reset}, {step}");
                    let (_dir, data, root, old) = a_player("in-the-window", with_films);
                    write(&data, "game-settings/gb/Other.json", "{}");
                    let (to, mut stars) = (data.clone(), crate::favorites::Favorites::load(&data));
                    at_step::once(step, move || match name {
                        "favorites.json" => assert!(stars.toggle("gb", "Kirby", Path::new(two)).unwrap()),
                        "settings.json" => write(&to, name, r#"{"onboarded": true, "appearance": "light", "mono_audio": true}"#),
                        _ => write(&to, name, r#"{"mine": 1}"#),
                    });
                    let go = |now: u64| if reset { super::reset(&data, &root, now, "1.1.0") } else { restore(&data, &old.dir, &root, now, "1.1.0") };
                    let said = go(1_792_748_400).map(|_| ());
                    assert!(!at_step::waiting(), "{at}: the step was reached");
                    let saved = std::fs::read_to_string(data.join(name)).unwrap_or_default();
                    let mine = if name == "favorites.json" { two } else if name == "settings.json" { "mono_audio" } else { "mine" };
                    assert!(saved.contains(mine), "{at}: lost: {saved}");
                    assert_eq!(said, Err(meanwhile(name)), "{at}");
                    assert_eq!((personal(&data), films(&data).first().map(|f| f.1)), (all_of_it(), with_films.then_some(5)), "{at}: as it was");
                    assert!(data.join("game-settings/gb/Other.json").exists() && !data.join(SWAP).exists(), "{at}");
                    let before = go(1_792_752_000).unwrap_or_else(|e| panic!("{at}: {e}"));
                    assert_eq!(std::fs::read_to_string(before.dir.join(name)).unwrap(), saved, "{at}: the next one has it");
                }
            }
        }
    }

    /// Two that replace whole sets of files: the second waits, then sees what the first one did. Another card is no reason to wait.
    #[test]
    fn restore_guard_waits_for_another_writer_and_takes_what_it_saved() {
        let (_dir, data, root, old) = a_player("two-writers", false);
        let writing = try_writing(&data).unwrap();
        assert!(try_writing(&data).is_none() && try_writing(&root).is_some());
        let first = {
            let data = data.clone();
            std::thread::spawn(move || {
                std::thread::sleep(Duration::from_millis(150));
                assert!(crate::favorites::Favorites::load(&data).toggle("gb", "Kirby", Path::new("/roms/gb/Kirby.gb")).unwrap());
                drop(writing);
            })
        };
        let before = restore(&data, &old.dir, &root, 1_792_748_400, "1.1.0").unwrap();
        first.join().unwrap();
        assert!(!data.join("favorites.json").exists());
        assert!(std::fs::read_to_string(before.dir.join("favorites.json")).unwrap().contains("Kirby"));
        assert!(try_writing(&data).is_some(), "free again");
    }

    /// A browser's patch upload chooses the patch on its own thread: made in the middle of a restore, the choice comes on top of
    /// the ones the restore brought.
    #[test]
    fn restore_guard_a_patch_chosen_meanwhile_joins_the_restored_ones() {
        use crate::softpatch::{selected_choice, set_selected_choice};
        let (_dir, data, root) = dirs("patch-meanwhile");
        device(&data);
        let (a, b) = (Path::new("/roms/gb/A.gb"), Path::new("/roms/gb/B.gb"));
        assert!(set_selected_choice(&data, a, Some("none")));
        let old = create(&data, &root, Reason::Manual, 1_792_744_800, "1.1.0").unwrap();
        assert!(set_selected_choice(&data, a, Some("other")));
        let (tx, rx) = std::sync::mpsc::channel();
        let to = data.clone();
        at_step::once("old-files-gone", move || {
            let (began, begins) = std::sync::mpsc::channel();
            tx.send(std::thread::spawn(move || {
                began.send(()).unwrap();
                set_selected_choice(&to, b, Some("none"))
            }))
            .unwrap();
            begins.recv().unwrap();
            std::thread::sleep(Duration::from_millis(150));
        });
        restore(&data, &old.dir, &root, 1_792_748_400, "1.1.0").unwrap();
        assert!(rx.recv().unwrap().join().unwrap());
        assert_eq!([a, b].map(|rom| selected_choice(&data, rom)), [Some("none".to_string()), Some("none".to_string())]);
    }

    /// A restore of a backup without films, or a reset, then more of the film is watched, then it is undone: the film goes on
    /// where the player was, also when the last place is still in a journal only.
    #[test]
    fn undoing_a_restore_without_films_keeps_the_newer_place() {
        use crate::pocket_media::progress::Store;
        for reset in [false, true] {
            for adopted in [false, true] {
                let at = format!("reset {reset}, adopted {adopted}");
                let (_dir, data, root, old) = a_player("films-undo", false);
                watch(&data, "A.mkv", 1);
                Store::new(&data).adopt().unwrap();
                let before = if reset { super::reset(&data, &root, 1_792_748_400, "1.1.0") } else { restore(&data, &old.dir, &root, 1_792_748_400, "1.1.0") }.unwrap();
                watch(&data, "A.mkv", 5);
                if adopted {
                    Store::new(&data).adopt().unwrap();
                }
                restore(&data, &before.dir, &root, 1_792_752_000, "1.1.0").unwrap_or_else(|e| panic!("{at}: {e}"));
                assert_eq!(films(&data), [("A.mkv".to_string(), 5)], "{at}");
                assert_eq!(personal(&data), all_of_it(), "{at}: undone");
                assert!(!before.manifest.files.iter().any(|f| MEDIA_FILES.contains(&f.as_str())), "{at}");
            }
        }
    }

    /// Neither the file nor its copy can be read: that stops no restore, or a Pocket with damaged settings could never have a
    /// good backup put back. Both lie in the backup made before, byte for byte, the damaged file under its name.
    #[test]
    fn restore_preserves_readable_generation_and_what_nobody_can_read() {
        for with_films in [false, true] {
            let (_dir, data, root, old) = a_player("both-damaged", with_films);
            for name in PERSONAL {
                write(&data, name, "{\"cut");
                write(&data, &format!("{name}.bak"), "\"cut too");
            }
            let before = restore(&data, &old.dir, &root, 1_792_748_400, "1.1.0").unwrap();
            for name in PERSONAL {
                assert_eq!(std::fs::read_to_string(before.dir.join(name)).unwrap(), "{\"cut", "{name}");
                assert_eq!(std::fs::read_to_string(before.dir.join(format!("{name}.bak"))).unwrap(), "\"cut too", "{name}");
            }
            assert_eq!(personal(&data), (false, String::new(), 0, Default::default()));
        }
    }

    /// The films' list is damaged and the backup says nothing of films: the restore leaves it alone, and so does the way back,
    /// which the damaged list would otherwise stop.
    #[test]
    fn restore_preserves_readable_generation_beside_a_damaged_films_list() {
        let (_dir, data, root, old) = a_player("films-damaged", false);
        write(&data, "media_progress.json", r#"{"schema":1,"items":"#);
        let before = restore(&data, &old.dir, &root, 1_792_748_400, "1.1.0").unwrap();
        restore(&data, &before.dir, &root, 1_792_752_000, "1.1.0").unwrap();
        assert_eq!(personal(&data), all_of_it());
        assert_eq!(std::fs::read_to_string(data.join("media_progress.json")).unwrap(), r#"{"schema":1,"items":"#);
    }

    /// A backup from before there were films says nothing about them: its restore leaves every one of their files as it is, and
    /// so does a reset of the settings.
    #[test]
    fn an_older_backup_and_a_reset_leave_the_films_places_alone() {
        let (_dir, data, root) = dirs("films-kept");
        device(&data);
        let old = create(&data, &root, Reason::Manual, 1_792_744_800, "1.0.2").unwrap();
        assert!(!old.manifest.files.iter().any(|f| MEDIA_FILES.contains(&f.as_str())));
        watch(&data, "A.mkv", 1);
        crate::pocket_media::progress::Store::new(&data).adopt().unwrap();
        watch(&data, "B.mkv", 2);
        let ours = |data: &Path| on_disk(data).into_iter().filter(|(p, _)| p.to_string_lossy().contains("media")).collect::<Vec<_>>();
        let before = ours(&data);
        assert!(before.len() >= 5, "the list, its copy, the floor and a journal: {}", before.len());
        restore(&data, &old.dir, &root, 1_792_748_400, "1.1.0").unwrap();
        assert!(ours(&data) == before, "a restore without films changed them");
        reset(&data, &root, 1_792_752_000, "1.1.0").unwrap();
        assert!(ours(&data) == before, "a reset changed them");
        assert_eq!(films(&data), [("A.mkv".to_string(), 1), ("B.mkv".to_string(), 2)]);
    }

    /// A backup with films puts their places back, and the backup made before has the last ones, so it can be undone. While one
    /// plays, or with a damaged list in the backup, nothing at all is restored.
    #[test]
    fn a_backup_with_films_restores_them_or_nothing() {
        let (_dir, data, root) = dirs("films-back");
        device(&data);
        watch(&data, "A.mkv", 1);
        crate::pocket_media::progress::Store::new(&data).adopt().unwrap();
        let b = create(&data, &root, Reason::Manual, 1_792_744_800, "1.1.0").unwrap();
        assert!(b.manifest.files.iter().any(|f| f == "media_progress.json"));
        assert!(allowed("media_progress.json") && ["media_progress.json.bak", "media_progress.next.json", "media/floor-a.json", "media/lock"].iter().all(|f| !allowed(f)));
        write(&data, "settings.json", r#"{"onboarded": true}"#);
        let playing = watch(&data, "A.mkv", 5);
        assert!(restore(&data, &b.dir, &root, 1_792_748_400, "1.1.0").unwrap_err().ends_with("Nothing was changed."));
        assert_eq!((films(&data)[0].1, list(&root).len()), (5, 1));
        assert_eq!(std::fs::read_to_string(data.join("settings.json")).unwrap(), r#"{"onboarded": true}"#);
        drop(playing);
        let before = restore(&data, &b.dir, &root, 1_792_748_400, "1.1.0").unwrap();
        assert_eq!(films(&data), [("A.mkv".to_string(), 1)]);
        assert!(std::fs::read_to_string(data.join("settings.json")).unwrap().contains("light"));
        restore(&data, &before.dir, &root, 1_792_752_000, "1.1.0").unwrap();
        assert_eq!(films(&data), [("A.mkv".to_string(), 5)], "undone");
        write(&b.dir, "media_progress.json", r#"{"schema":1,"items":"#);
        assert!(restore(&data, &b.dir, &root, 1_792_755_600, "1.1.0").unwrap_err().ends_with("Nothing was changed."));
        assert_eq!(std::fs::read_to_string(data.join("settings.json")).unwrap(), r#"{"onboarded": true}"#);
        assert_eq!(films(&data), [("A.mkv".to_string(), 5)]);
    }

    /// 5000 films in the list and one more that found no room, or a journal the card fails to read: the backup made before a
    /// restore would miss a place, so nothing is restored. Once it can hold all of them it goes through and can be undone.
    #[test]
    fn a_restore_that_could_not_be_undone_is_refused() {
        use crate::pocket_media::progress::{FromBackup, Store, MAX_ITEMS};
        let (_dir, data, root) = dirs("films-full");
        device(&data);
        watch(&data, "A.mkv", 1);
        Store::new(&data).adopt().unwrap();
        let b = create(&data, &root, Reason::Manual, 1_792_744_800, "1.1.0").unwrap();
        let films_at = |data: &Path| films(data).into_iter().collect::<std::collections::BTreeMap<_, _>>();
        let refused = |why: &str| {
            let (was, before) = (on_disk(&data), films_at(&data));
            let said = restore(&data, &b.dir, &root, 1_792_748_400, "1.1.0").map(|_| ()).unwrap_err();
            assert!(said.contains(why) && said.ends_with("Nothing was changed."), "{said}");
            assert!(on_disk(&data) == was && list(&root).len() == 1, "{why}: something changed");
            before
        };

        watch(&data, "B.mkv", 2);
        crate::durable::sim::insert(&data, |c| c.unreadable.extend(["000.log".to_string()]));
        refused("can't be read");
        crate::durable::sim::eject();
        assert_eq!(films_at(&data), [("A.mkv".to_string(), 1), ("B.mkv".to_string(), 2)].into(), "both still there");

        let item = |i| format!(r#"{{"kind":"video","root":"vfat-1","rel":"Old/{i}.mkv","size":9,"mtime":0,"mark":"m","pos_ms":7,"dur_ms":9,"done":true,"s":1,"n":1,"at":0}}"#);
        let full = format!(r#"{{"schema":1,"epoch":1,"next_s":1,"items":[{}]}}"#, (0..MAX_ITEMS).map(item).collect::<Vec<_>>().join(","));
        Store::new(&data).stopped(|| ()).unwrap().clear().unwrap();
        Store::new(&data).stopped(|| ()).unwrap().restore(FromBackup::read(full.into_bytes()).unwrap()).unwrap();
        watch(&data, "New.mkv", 5);
        let all = refused("Your watch history is full.");
        assert_eq!((all.len(), all["New.mkv"]), (MAX_ITEMS + 1, 5));
        assert_eq!(films_at(&data), all);

        let old = Store::new(&data).look().unwrap().items.into_iter().find(|i| i.media.rel == "Old/7.mkv").unwrap();
        Store::new(&data).forget(&[old.media.key()]).unwrap();
        let all = films_at(&data);
        assert_eq!((all.len(), all["New.mkv"]), (MAX_ITEMS, 5));
        let before = restore(&data, &b.dir, &root, 1_792_748_400, "1.1.0").unwrap();
        assert_eq!(films(&data), [("A.mkv".to_string(), 1)]);
        restore(&data, &before.dir, &root, 1_792_752_000, "1.1.0").unwrap();
        assert_eq!(films_at(&data), all, "undone, with every place");
    }

    /// The card can't say whether a file is there, for the films' places, a list or a game's settings: the backup made before
    /// would miss it and the restore replace it. So nothing is restored, and the next try with a card that answers can be undone.
    #[test]
    fn a_file_the_card_cannot_tell_of_stops_a_restore() {
        use crate::durable::sim::{self, Fault, Op};
        for name in ["media_progress.json", "library.json", "settings.json", "Game.json"] {
            let (_dir, data, root) = dirs("cant-tell");
            device(&data);
            watch(&data, "A.mkv", 1);
            crate::pocket_media::progress::Store::new(&data).adopt().unwrap();
            let b = create(&data, &root, Reason::Manual, 1_792_744_800, "1.1.0").unwrap();
            watch(&data, "A.mkv", 5);
            write(&data, "library.json", NOTES);
            // What the restore takes over first is no change; so it is done before.
            crate::pocket_media::progress::Store::new(&data).stopped(|| ()).unwrap().adopt().unwrap();
            let settings = |data: &Path| on_disk(data).into_iter().filter(|(p, _)| !p.starts_with(data.join("media"))).collect::<Vec<_>>();
            let was = settings(&data);
            sim::insert(&data, |c| c.rule = Some(Box::new(move |op, n| (op == Op::Look && n == name).then_some(Fault::Errno(libc::EIO)))));
            let said = restore(&data, &b.dir, &root, 1_792_748_400, "1.1.0").map(|_| ());
            sim::eject();
            assert!(said.as_ref().is_err_and(|e| e.ends_with("Nothing was changed.")), "{name}: {said:?}");
            assert!(settings(&data) == was, "{name}: something changed");
            assert_eq!((films(&data), std::fs::read_dir(&root).unwrap().count()), (vec![("A.mkv".to_string(), 5)], 1), "{name}: no half backup");
            let before = restore(&data, &b.dir, &root, 1_792_748_400, "1.1.0").unwrap();
            assert_eq!(films(&data), [("A.mkv".to_string(), 1)]);
            restore(&data, &before.dir, &root, 1_792_752_000, "1.1.0").unwrap();
            assert_eq!(films(&data), [("A.mkv".to_string(), 5)], "{name}: undone");
            let tetris = crate::library_meta::LibraryMeta::load(&data).get(Path::new(GAME));
            assert_eq!((tetris.note.as_str(), tetris.secs), ("level 9", 5400), "{name}: undone");
        }
    }

    /// The card doesn't give the films' list back, neither before nor after it was written: the player reads why in a sentence
    /// the app has in every language, and nothing is restored.
    #[test]
    fn a_films_list_the_card_does_not_give_back_is_said_in_plain_words() {
        for names in [&["media_progress.json"][..], &["media_progress.json", "media_progress.json.bak"]] {
            let card = card_with_films();
            crate::durable::sim::insert(&card, |c| c.unreadable.extend(names.iter().map(|n| n.to_string())));
            let said = restore_old(&card).map(|_| ());
            crate::durable::sim::eject();
            assert_eq!(said, Err(CARD_NOT_ANSWERING.to_string()), "{names:?}");
            assert_eq!((films(&card.join("data")), list(&card.join("backups")).len()), (vec![("A.mkv".to_string(), 5)], 0), "{names:?}");
        }
    }

    /// A card with films' places: A.mkv at 1 in the backup `old`, at 5 now, and no folder for backups yet.
    fn card_with_films() -> TestDir {
        let (d, data, _) = dirs("films-card");
        device(&data);
        watch(&data, "A.mkv", 1);
        crate::pocket_media::progress::Store::new(&data).adopt().unwrap();
        let b = create(&data, &d.join("first"), Reason::Manual, 1_792_744_800, "1.1.0").unwrap();
        std::fs::rename(&b.dir, d.join("old")).unwrap();
        std::fs::remove_dir(d.join("first")).unwrap();
        watch(&data, "A.mkv", 5);
        d
    }

    fn restore_old(card: &Path) -> Result<Backup, String> {
        restore(&card.join("data"), &card.join("old"), &card.join("backups"), 1_792_748_400, "1.1.0")
    }

    /// Where A.mkv stopped last is still there: in the list, or in a backup the page shows.
    fn last_place_is_kept(card: &Path) -> bool {
        let backed_up = |b: &Backup| std::fs::read_to_string(b.dir.join("media_progress.json")).is_ok_and(|t| t.contains(r#""pos_ms":5"#));
        // A cut in the middle of the switch can leave a list the player is asked about first: then the backup has to have it.
        use crate::pocket_media::progress::{Store, Trouble, Unclear};
        let asked = matches!(Store::new(&card.join("data")).look(), Err(Trouble::Unclear(Unclear::Interrupted, _)));
        !asked && films(&card.join("data")) == [("A.mkv".to_string(), 5)] || list(&card.join("backups")).iter().any(backed_up)
    }

    /// What a cut left, with one or the other place of the floor torn by it. Where the player is then asked about the list, which
    /// is counted: whatever they choose, the backup made before goes in, and the film goes on where it stopped last.
    fn interrupted_lists_are_whole_again(card: &Path, at: &str) -> usize {
        let torn = ["media/floor-a.json", "media/floor-b.json"].into_iter().filter(|place| {
            let left = TestDir::new("films-card-torn");
            crate::durable::sim::copy_tree(card, &left);
            let floor = left.join("data").join(place);
            let Ok(whole) = std::fs::read(&floor) else { return false };
            std::fs::write(&floor, &whole[..whole.len() / 2]).unwrap();
            an_interrupted_list_is_whole_again(&left, &format!("{at}, {place} torn"))
        });
        torn.count()
    }

    fn an_interrupted_list_is_whole_again(card: &Path, at: &str) -> bool {
        use crate::pocket_media::progress::{Repair, Store, Trouble, Unclear};
        let data = card.join("data");
        let Err(Trouble::Unclear(Unclear::Interrupted, copies)) = Store::new(&data).look() else { return false };
        let before = list(&card.join("backups")).into_iter().find(|b| b.manifest.reason == Reason::BeforeRestore).unwrap_or_else(|| panic!("{at}: no way back"));
        assert!(restore(&data, &before.dir, &card.join("backups"), 1_792_752_000, "1.1.0").unwrap_err().ends_with("Nothing was changed."), "{at}: asked first");
        for (i, choice) in copies.iter().map(|c| Repair::Use(c.0)).chain([Repair::Fresh]).enumerate() {
            let left = TestDir::new("films-card-asked");
            crate::durable::sim::copy_tree(card, &left);
            let data = left.join("data");
            Store::new(&data).stopped(|| ()).unwrap_or_else(|e| panic!("{at}: {e}")).repair(choice).unwrap_or_else(|e| panic!("{at}, {choice:?}: {e}"));
            let before = left.join("backups").join(before.dir.file_name().unwrap());
            restore(&data, &before, &left.join("backups"), 1_792_755_600 + i as u64, "1.1.0").unwrap_or_else(|e| panic!("{at}, {choice:?}: {e}"));
            assert_eq!(films(&data), [("A.mkv".to_string(), 5)], "{at}, {choice:?}");
            assert!(std::fs::read_to_string(data.join("settings.json")).is_ok_and(|s| s.contains("light")), "{at}, {choice:?}: the settings too");
        }
        true
    }

    /// The power goes at every step of a restore: the last place is in the list, or in the backup made before, which then has
    /// its own name on the card and every folder on the way to it. A list that was interrupted can be made whole from it.
    #[test]
    fn a_power_cut_in_a_restore_leaves_the_last_places_or_their_backup() {
        for fat in [false, true] {
            let mut asked = 0;
            let act = |card: &Path| drop(restore_old(card));
            crate::durable::sim::every_cut(&card_with_films(), |c| c.fat = fat, act, |left, cut, loss| {
                assert!(last_place_is_kept(left), "fat {fat}, step {cut:?}, {loss:?}");
                asked += interrupted_lists_are_whole_again(left, &format!("fat {fat}, step {cut:?}, {loss:?}"));
                assert!(cut.is_some() || films(&left.join("data")) == [("A.mkv".to_string(), 1)], "fat {fat}, {loss:?}: restored, then gone");
            });
            assert!(asked > 0, "fat {fat}: no cut interrupted the list");
            println!("fat {fat}: {asked} interrupted lists made whole again");
        }
    }

    /// The card refuses to sync the folder of the backups, each time it is asked to in turn. Nothing is restored and no backup
    /// shown; the next try goes through, and the power going right after it takes nothing.
    #[test]
    fn a_backup_whose_name_is_not_on_the_card_stops_a_restore() {
        use crate::durable::sim::{self, Fault, Loss, Op};
        for fat in [false, true] {
            for nth in 0.. {
                let card = card_with_films();
                let mut asked = 0;
                sim::insert(&card, |c| {
                    c.fat = fat;
                    c.rule = Some(Box::new(move |op, name| {
                        let here = op == Op::SyncDir && name == "backups";
                        asked += usize::from(here);
                        (here && asked == nth + 1).then_some(Fault::Errno(libc::EIO))
                    }));
                });
                let first = restore_old(&card);
                if first.is_ok() {
                    sim::eject();
                    assert!(nth >= 2, "the way to the folder, and the backup's name in it");
                    break;
                }
                let at = format!("fat {fat}, sync {nth}");
                assert!(first.unwrap_err().ends_with("Nothing was changed."), "{at}");
                assert_eq!((films(&card.join("data")), list(&card.join("backups")).len()), (vec![("A.mkv".to_string(), 5)], 0), "{at}");
                restore_old(&card).unwrap_or_else(|e| panic!("{at}: {e}"));
                let left = TestDir::new("films-card-left");
                sim::eject().after(Loss::All, &left);
                assert_eq!(films(&left.join("data")), [("A.mkv".to_string(), 1)], "{at}");
                assert!(last_place_is_kept(&left), "{at}: the way back is gone");
            }
        }
    }

    /// A card that can't prove its syncs still gets a backup by hand. As the way back of a restore it is not enough.
    #[test]
    fn an_unproven_backup_is_no_way_back() {
        use crate::durable::sim::{self, Fault, Op};
        // From the first sync on, on the way to the folder, or only once the backup gets its name in it.
        for proven in 0..2 {
            let card = card_with_films();
            let mut asked = 0;
            sim::insert(&card, |c| {
                c.kernel = "4.9.191".into();
                c.rule = Some(Box::new(move |op, name| {
                    let here = op == Op::SyncDir && name == "backups";
                    asked += usize::from(here);
                    (here && asked > proven).then_some(Fault::Errno(libc::EINVAL))
                }));
            });
            let refused = restore_old(&card).map(|_| ());
            let kept = (films(&card.join("data")), list(&card.join("backups")).len());
            let by_hand = create(&card.join("data"), &card.join("backups"), Reason::Manual, 1_792_744_800, "1.1.0").map(|_| ());
            sim::eject();
            assert!(refused.as_ref().is_err_and(|e| e.ends_with("Nothing was changed.")), "{proven} proven: {refused:?}");
            assert_eq!(kept, (vec![("A.mkv".to_string(), 5)], 0), "{proven} proven");
            assert_eq!((by_hand, list(&card.join("backups")).len()), (Ok(()), 1), "{proven} proven");
        }
    }

    /// Someone edits the list so that it names the films' places twice: the second one must not be copied over the store's file.
    #[test]
    fn a_backup_that_names_the_films_twice_changes_nothing() {
        let (_dir, data, root) = dirs("films-twice");
        device(&data);
        watch(&data, "A.mkv", 1);
        crate::pocket_media::progress::Store::new(&data).adopt().unwrap();
        let b = create(&data, &root, Reason::Manual, 1_792_744_800, "1.1.0").unwrap();
        let mut m = b.manifest.clone();
        m.files.push("media_progress.json".into());
        std::fs::write(b.dir.join(MANIFEST), serde_json::to_vec(&m).unwrap()).unwrap();
        let text = std::fs::read_to_string(b.dir.join("media_progress.json")).unwrap();
        write(&b.dir, "media_progress.json", &text.replace("\"epoch\":1", "\"epoch\":9"));
        watch(&data, "A.mkv", 5);
        let was = on_disk(&data);
        assert!(restore(&data, &b.dir, &root, 1_792_748_400, "1.1.0").unwrap_err().ends_with("Nothing was changed."));
        assert!(on_disk(&data) == was && list(&root).len() == 1);
        assert_eq!(films(&data), [("A.mkv".to_string(), 5)]);
    }

    #[test]
    fn a_changed_backup_writes_nothing_outside_and_a_damaged_one_changes_nothing() {
        let (_dir, data, root) = dirs("hostile");
        device(&data);
        let b = create(&data, &root, Reason::Manual, 1_792_744_800, "1.2.3").unwrap();
        // Someone edits the list over the share.
        let mut m = b.manifest.clone();
        m.files.push("../../evil.json".into());
        m.files.push("share/password".into());
        std::fs::write(b.dir.join(MANIFEST), serde_json::to_vec(&m).unwrap()).unwrap();
        write(&b.dir, "share/password", "attacker");
        restore(&data, &b.dir, &root, 1_792_748_400, "1").unwrap();
        assert_eq!(std::fs::read_to_string(data.join("share/password")).unwrap(), "secret");
        assert!(!data.parent().unwrap().join("evil.json").exists());
        // A file the list names is gone: refused before anything changed.
        write(&data, "settings.json", r#"{"onboarded": true, "appearance": "automatic"}"#);
        std::fs::remove_file(b.dir.join("leds.json")).unwrap();
        assert!(restore(&data, &b.dir, &root, 1_792_752_000, "1").is_err());
        assert!(std::fs::read_to_string(data.join("settings.json")).unwrap().contains("automatic"));
    }

    #[test]
    fn extended_user_configs_are_backed_up_restored_and_reset_cleanly() {
        let (_dir, data, root) = dirs("extended-configs");
        device(&data);
        let resettable = [
            "display.json",
            "night-light.json",
            "shelf_space.json",
            "controllers.json",
            "brick-keys.json",
            "brick-lights.json",
        ];
        for f in resettable {
            write(&data, f, &format!(r#"{{"file":"{f}"}}"#));
        }
        write(&data, "softpatches.json", r#"{"gba/game.gba":"patch.ips"}"#);

        let b = create(&data, &root, Reason::Manual, 1_792_744_800, "0.12.1").unwrap();
        for f in resettable.into_iter().chain(["softpatches.json"]) {
            assert!(b.manifest.files.iter().any(|x| x == f), "{f} must be included in backup manifest");
            assert!(b.dir.join(f).exists(), "{f} must be copied into backup folder");
        }

        // Reset settings clears resettable user settings while keeping softpatches.json intact (like fallback.json).
        reset(&data, &root, 1_792_748_400, "0.12.1").unwrap();
        for f in resettable {
            assert!(!data.join(f).exists(), "{f} must be cleared on reset");
        }
        assert!(data.join("softpatches.json").exists(), "softpatches.json must survive settings reset");

        // Restoring the manual backup puts every single config back.
        std::fs::remove_file(data.join("softpatches.json")).unwrap();
        restore(&data, &b.dir, &root, 1_792_752_000, "0.12.1").unwrap();
        for f in resettable.into_iter().chain(["softpatches.json"]) {
            assert!(data.join(f).exists(), "{f} must be restored from backup");
        }
    }

    /// A start that couldn't read the settings holds every other save of them back. The reset the player asks for goes through
    /// once its backup has them, and not while the card gives no answer.
    #[test]
    fn a_reset_goes_through_after_a_start_that_could_not_read_the_settings() {
        use crate::settings::{next_start, Appearance, Settings};
        let (_dir, data, root) = dirs("reset-unread");
        device(&data);
        let own = Settings { onboarded: true, appearance: Appearance::Light, hidden_systems: vec!["ports".into()], ..Default::default() };
        assert!(own.save(&data));
        let files = [data.join("settings.json"), data.join("settings.json.bak")];
        let started = {
            let _fault = crate::fsutil::no_answer::reads(&files);
            Settings::load(&data)
        };
        assert!(!started.save(&data));
        crate::fsutil::card_cant_read(Some(&files[0]));
        let refused = reset(&data, &root, 1_792_744_800, "1.2.3").map(|_| ());
        crate::fsutil::card_cant_read(None);
        assert_eq!(refused, Err(NOT_RESET.to_string()));
        assert_eq!(serde_json::from_slice::<Settings>(&std::fs::read(&files[0]).unwrap()).unwrap(), own, "nothing was reset");
        let backup = reset(&data, &root, 1_792_748_400, "1.2.3").unwrap();
        assert_eq!(serde_json::from_slice::<Settings>(&std::fs::read(backup.dir.join("settings.json")).unwrap()).unwrap(), own, "the way back");
        // What the app holds is still not what was saved: it doesn't get over the reset either.
        assert!(!started.save(&data));
        next_start(&data);
        let s = Settings::load(&data);
        assert_eq!((s.appearance, s.hidden_systems.len(), s.onboarded), (Appearance::Dark, 0, true));
        assert!(s.save(&data));
    }
}
