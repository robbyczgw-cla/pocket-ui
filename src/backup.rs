//! Settings → Backup & reset: pocket-ui's settings and library notes copied to a dated folder on the card, put back
//! from one, and pocket-ui's settings back to how they start (after an automatic backup).
//!
//! Only pocket-ui's own files, by name (`SETTINGS_FILES`, `SERVICE_FILES`, `LIBRARY_FILES`, `SETTINGS_DIRS`): never the
//! games, saves or states (those have `backup_saves`), never a file of ROCKNIX (system.cfg included), never secrets (the file-sharing password in
//! `share/`, the RetroAchievements token), never what the Store installed (`store/` must match the files on the card)
//! nor the notes pocket-ui uses to undo CPU and fan changes (`restore.json` and friends), which describe the running
//! system and not a choice. A backup folder holds copies of those files and a `backup.json` listing them; a restore
//! reads only names of the list above, so a folder changed on the network share can't write anywhere else.
//! Every call reads and writes files: run them on a thread.

use std::path::{Path, PathBuf};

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
        None => SETTINGS_FILES.contains(&first) || SERVICE_FILES.contains(&first) || LIBRARY_FILES.contains(&first),
        Some(_) => SETTINGS_DIRS.contains(&first) && !downloaded(rel),
    }
}

/// What a download keeps in a settings folder: Android's cheat database (`cheat_data::android_pack`, its description and
/// a download's leftovers) lies right in `cheats/`, whose settings are one folder down (`cheats/<system>/<game>.json`).
/// Like what the Store installed it is no choice: never in a backup, never written by a restore, kept by a reset.
pub fn downloaded(rel: &str) -> bool {
    rel.strip_prefix("cheats/").is_some_and(|rest| !rest.contains('/'))
}

/// What of `data_dir` goes into a backup: the listed files that are there, and every plain file under the settings
/// folders (no links, nothing that isn't a regular file).
pub fn collect(data_dir: &Path) -> Vec<String> {
    let mut out: Vec<String> = SETTINGS_FILES
        .iter()
        .chain(SERVICE_FILES)
        .chain(LIBRARY_FILES)
        .filter(|f| std::fs::symlink_metadata(data_dir.join(f)).is_ok_and(|m| m.is_file()))
        .map(|f| f.to_string())
        .collect();
    for dir in SETTINGS_DIRS {
        let mut stack = vec![PathBuf::from(dir)];
        while let Some(rel) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(data_dir.join(&rel)) else { continue };
            for e in rd.flatten() {
                let Ok(m) = e.path().symlink_metadata() else { continue };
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
    out.sort();
    out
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

/// Copies pocket-ui's settings and library notes from `data_dir` into a new dated folder under `root`.
pub fn create(data_dir: &Path, root: &Path, reason: Reason, now: u64, app: &str) -> Result<Backup, String> {
    // The lists a game's end hands to the card writer are copied as they are now, not as they were. A writer that doesn't
    // get them onto the card in time (`fsutil::SETTLE_LIMIT`): no backup, and so no restore either, whose files a write
    // still waiting would put back over (review of the bounded settle).
    if !crate::fsutil::settle() {
        return Err(CARD_NOT_ANSWERING.to_string());
    }
    let files = collect(data_dir);
    let dir = folder_name(root, now);
    let tmp = root.join(format!(".making-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&tmp);
    std::fs::create_dir_all(&tmp).map_err(|e| format!("{}: {e}", tmp.display()))?;
    let mut bytes = 0;
    let copied = (|| {
        for rel in &files {
            let data = std::fs::read(data_dir.join(rel)).map_err(|e| format!("{rel}: {e}"))?;
            bytes += data.len() as u64;
            let to = tmp.join(rel);
            if let Some(parent) = to.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
            }
            crate::fsutil::write_atomic_bulk(&to, &data).map_err(|e| format!("{rel}: {e}"))?;
        }
        let manifest = Manifest { version: 1, created: now, reason, app: app.to_string(), files: files.clone() };
        // Plain, without write_json's .bak twin: the folder holds what its list names and the list.
        let json = serde_json::to_vec_pretty(&manifest).map_err(|e| format!("{MANIFEST}: {e}"))?;
        crate::fsutil::write_atomic(&tmp.join(MANIFEST), &json).map_err(|e| format!("{MANIFEST}: {e}"))?;
        // Whole or not at all: the folder gets its dated name only once everything is in it.
        std::fs::rename(&tmp, &dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        Ok::<Manifest, String>(manifest)
    })();
    match copied {
        Ok(manifest) => Ok(Backup { dir, manifest, bytes }),
        Err(e) => {
            let _ = std::fs::remove_dir_all(&tmp);
            Err(format!("The backup couldn't be written ({e}). Nothing was changed."))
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

/// Puts a backup back: every listed name (`allowed` only, plain files only) is copied into `data_dir`, and what the
/// backup didn't have is removed, so settings and library are as they were then. Makes a backup of now first
/// (`Reason::BeforeRestore`, under `root`), so a restore can be undone. Returns that backup.
pub fn restore(data_dir: &Path, backup: &Path, root: &Path, now: u64, app: &str) -> Result<Backup, String> {
    let manifest: Manifest = serde_json::from_slice(&std::fs::read(backup.join(MANIFEST)).map_err(|e| format!("{MANIFEST}: {e}"))?)
        .map_err(|e| format!("The backup's list can't be read ({e}). Nothing was changed."))?;
    let files: Vec<&String> = manifest.files.iter().filter(|f| allowed(f)).collect();
    // Everything is read before anything changes: a damaged backup leaves the settings as they are.
    let mut data = Vec::new();
    for rel in &files {
        let from = backup.join(rel);
        if !from.symlink_metadata().is_ok_and(|m| m.is_file()) {
            return Err(format!("{rel} is missing from the backup. Nothing was changed."));
        }
        data.push(std::fs::read(&from).map_err(|e| format!("{rel}: {e}. Nothing was changed."))?);
    }
    let before = create(data_dir, root, Reason::BeforeRestore, now, app)?;
    clear(data_dir, true, &[])?;
    for (rel, bytes) in files.iter().zip(data) {
        let to = data_dir.join(rel);
        if let Some(parent) = to.parent() {
            std::fs::create_dir_all(parent).map_err(|e| format!("{}: {e}", parent.display()))?;
        }
        crate::fsutil::write_atomic_bulk(&to, &bytes).map_err(|e| format!("{rel}: {e}"))?;
    }
    Ok(before)
}

/// Removes pocket-ui's settings (and with `all`, the service settings and the library's notes too) from `data_dir`,
/// with their `.bak` copies, so nothing comes back from those. `keep`: the files that stay.
fn clear(data_dir: &Path, all: bool, keep: &[&str]) -> Result<(), String> {
    let mut names: Vec<&str> = SETTINGS_FILES.iter().copied().filter(|f| !keep.contains(f)).collect();
    if all {
        names.extend(SERVICE_FILES);
        names.extend(LIBRARY_FILES);
    }
    for f in names {
        for name in [f.to_string(), format!("{f}.bak")] {
            match std::fs::remove_file(data_dir.join(&name)) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("{name}: {e}")),
                _ => {}
            }
        }
    }
    for d in SETTINGS_DIRS {
        // `cheats/`: only its system folders; the downloaded database beside them stays (`downloaded`).
        let gone = if *d == "cheats" {
            match std::fs::read_dir(data_dir.join(d)) {
                Ok(entries) => entries.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).try_for_each(|e| std::fs::remove_dir_all(e.path())),
                Err(e) => Err(e),
            }
        } else {
            std::fs::remove_dir_all(data_dir.join(d))
        };
        match gone {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(format!("{d}: {e}")),
            _ => {}
        }
    }
    Ok(())
}

/// pocket-ui's settings back to how they start, after a backup (`Reason::BeforeReset`): the look, sounds, haptics,
/// LEDs, sleep, performance, Curator and every console's and game's Options. Kept: the library's notes, Sync and
/// Tailscale, the accounts, what the Store installed, and the first start counted as done (with the update and store
/// addresses), so the Pocket opens on Home and not on the welcome. Returns the backup.
///
/// The two files a start can't do without are written over the old ones before anything is removed: a power cut never
/// leaves the Pocket without them, and a card that refuses one leaves the settings as they were, and says so. That needs
/// what the four names (each file and its `.bak`) held before: one that can't be read, or is no plain file, stops the reset
/// before its first write. The `.bak` can be the only good copy left, and no backup holds it. What stays of the settings
/// comes from those same bytes (`settings_held`).
pub fn reset(data_dir: &Path, root: &Path, now: u64, app: &str) -> Result<Backup, String> {
    let backup = create(data_dir, root, Reason::BeforeReset, now, app)?;
    // Curator's start settings in a file of their own: without one, a Pocket past its first start counts as set up by an
    // older version and keeps that one's (`Prefs::load`).
    use crate::curator::prefs;
    let held = |file: &str| {
        let path = data_dir.join(file);
        [path.clone(), crate::fsutil::backup_path(&path)]
            .into_iter()
            .map(|p| match crate::fsutil::read_to_put_back(&p) {
                Ok(was) => Ok((p, was)),
                Err(e) => {
                    eprintln!("reset: {} can't be kept for putting it back: {e}", p.display());
                    Err(NOT_RESET.to_string())
                }
            })
            .collect::<Result<Vec<_>, String>>()
    };
    let curator = held(prefs::FILE)?;
    let old = settings_held(&held(crate::settings::FILE)?)?;
    if !prefs::Prefs::default().save(data_dir) {
        return Err(NOT_RESET.into());
    }
    // The version whose new cards were seen stays, so a reset never brings "New in this version" back (`features`).
    let settings = crate::settings::Settings { onboarded: true, update_url: old.update_url, store_url: old.store_url, seen_version: old.seen_version, ..Default::default() };
    if !settings.save(data_dir) {
        // Each of them, also when the one before it fails.
        let failed = curator
            .iter()
            .filter(|(path, was)| match was {
                Some(bytes) => crate::fsutil::write_atomic(path, bytes).is_err(),
                None => std::fs::remove_file(path).is_err_and(|e| e.kind() != std::io::ErrorKind::NotFound),
            })
            .count();
        return Err(if failed == 0 { NOT_RESET } else { PARTLY_RESET }.into());
    }
    clear(data_dir, false, &[prefs::FILE, crate::settings::FILE]).map_err(|e| {
        eprintln!("reset: {e}");
        PARTLY_RESET.to_string()
    })?;
    Ok(backup)
}

/// The settings in the bytes a reset holds of settings.json and its `.bak` (in this order): the first that can be read as
/// settings. Never from a read of its own: one the card refuses only once would give the start settings, and the reset would
/// write them over the only good copy. With neither usable, a `.bak` that is there stops the reset, because no backup holds
/// it; without one there is nothing to lose, the backup has the damaged settings.json.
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

    /// A data folder as on the device: settings, notes, and things that are never backed up.
    fn device(data: &Path) {
        write(data, "settings.json", r#"{"onboarded": true, "appearance": "light", "store_url": "file:///s/catalog.json"}"#);
        write(data, "leds.json", "{}");
        write(data, "library.json", r#"{"games": {}}"#);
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
        let names = collect(&data);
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
                    assert_eq!(std::fs::read_to_string(backup.dir.join("settings.json")).ok().as_deref(), settings, "{at}: the backup");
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

    /// A file that can't be removed after the new ones are in: said as what it is, with the backup as the way back, and the
    /// next start is a whole one with the start settings.
    #[test]
    fn a_reset_that_stops_between_its_steps_names_its_backup() {
        let (_dir, data, root) = dirs("reset-partly");
        device(&data);
        std::fs::remove_file(data.join("leds.json")).unwrap();
        write(&data, "leds.json/note", "mine");
        assert_eq!(reset(&data, &root, 1_792_744_800, "1.2.3").map(|_| ()), Err(PARTLY_RESET.to_string()));
        let s = crate::settings::Settings::load(&data);
        assert!(s.onboarded && !s.damaged && s.appearance == crate::settings::Appearance::Dark);
        assert_eq!(crate::curator::prefs::Prefs::load(&data), crate::curator::prefs::Prefs::default());
        let backups = list(&root);
        assert_eq!(backups.len(), 1);
        assert!(std::fs::read_to_string(backups[0].dir.join("settings.json")).unwrap().contains("light"));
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
        write(&data, "library.json", r#"{"games": {"x": 1}}"#);
        write(&data, "favorites.json", "[]");
        let before = restore(&data, &b.dir, &root, 1_792_748_400, "1.2.4").unwrap();
        assert_eq!(before.manifest.reason, Reason::BeforeRestore);
        assert!(std::fs::read_to_string(data.join("settings.json")).unwrap().contains("light"));
        assert_eq!(std::fs::read_to_string(data.join("library.json")).unwrap(), r#"{"games": {}}"#);
        assert!(!data.join("game-settings/snes/Other.json").exists() && !data.join("favorites.json").exists(), "as it was then");
        assert!(data.join("retroachievements.json").exists() && data.join("store/installed.json").exists(), "never touched");
        assert!(before.dir.join("favorites.json").exists(), "the state before the restore is kept");
        assert_eq!(list(&root).len(), 2);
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
}
