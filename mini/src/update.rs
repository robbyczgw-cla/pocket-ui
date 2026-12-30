//! pocket-ui mini's own updates, from our signed channel as the big pocket-ui's (docs/UPDATE-CHANNEL.md): one
//! `update.json` with its `update.json.sig`, signed with the same store key and checked with the same code
//! (`pocket_ui::signed_data`, `PUBLIC_KEY`). The mini's list is a channel of its own, `updates/mini/`, and its release
//! sits under `"mini"` with `"platform": "miyoo-armv7"`: a Linux pocket-ui reads `app`/`os` only and never sees it, and
//! the mini takes nothing but a `mini` entry for its platform.
//!
//! **Only what changed.** The list names every file of the app folder with its size and SHA-256; the mini downloads only
//! the files whose bytes differ from its own (the program, usually, and a script now and then), into
//! `.pocket-mini/update/staging/`, each checked against its size and checksum before anything is swapped.
//!
//! **Swapped on the card itself:**
//!   1. Save the current files as `.prev` before writing the journal (`pending.list` and `pending.version`).
//!   2. Rename each staged file directly over its destination, leaving both startup paths in place.
//!   3. Write `pending.swapped` and start the app's `launch.sh` again, which starts the new version.
//!   The app's `launch.sh` goes back to the `.prev` files when the journal is there and the swap was cut short
//!   (power off), the program is missing, or the new version did not come up once; the version that came up removes
//!   the journal after its first good five seconds (`confirm`). The `.prev` files stay: the version before is kept.
//!
//! **Without Wi-Fi:** an update file `pocket-ui-mini-update-<version>.zip` in the card's top folder (its files stored,
//! not compressed: read straight from the card, `pocket_ui::archive::stored_entries`) is found at start and installed
//! the same way, from the same signed list inside it.
//!
//! Looked for only while Wi-Fi is up, at most every six hours, never during a game (the mini is not running then).

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

pub const CHANNEL: &str = "https://pocketui.xyz/updates/mini/update.json";
pub const PLATFORM: &str = "miyoo-armv7";
/// Look again after this long (a press on Settings › Updates looks at once).
pub const EVERY: u64 = 6 * 3600;
const MAX_LIST: u64 = 256 * 1024;
const MAX_FILE: u64 = 64 << 20;

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct FileEntry {
    /// In the app folder (`Apps/pocket-ui mini.pak/`): "bin/pocket-mini", "launch.sh".
    pub path: String,
    pub sha256: String,
    pub size: u64,
    /// Absolute, or relative to update.json; in an update file on the card: "files/<path>" inside it.
    pub url: String,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct MiniRelease {
    pub version: String,
    pub platform: String,
    pub files: Vec<FileEntry>,
    #[serde(default)]
    pub notes: String,
}

#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct MiniManifest {
    pub format: u32,
    #[serde(default)]
    pub mini: Option<MiniRelease>,
}

/// The files an update may write, in the app folder. Never `config.sh` (the player's device settings) and nothing
/// outside the folder.
const ALLOWED: [&str; 5] = ["bin/pocket-mini", "launch.sh", "config.json", "VERSION", "README.txt"];

pub fn allowed_path(p: &str) -> bool {
    ALLOWED.contains(&p)
}

/// The version on the card: the app folder's VERSION ("0.2.0 dbfb42777 …"), else this program's.
pub fn installed_version(pak: &Path) -> String {
    std::fs::read_to_string(pak.join("VERSION")).ok().and_then(|v| v.split_whitespace().next().map(str::to_string)).unwrap_or_else(|| env!("CARGO_PKG_VERSION").to_string())
}

/// A test channel (for tests on a device): this file in the card's top folder, its
/// first line the list's address (`http://192.0.2.10:8790/mini/update.json`). While it is there, and only then, a list
/// may come over plain http from that address and may be signed with the test key in `<data>/update/test-key.pub`
/// (the signature is still required); without it only our store key over https counts.
pub const CHANNEL_FILE: &str = "pocket-ui-mini-channel.txt";

/// The test channel's address, when the card has the file.
pub fn test_channel(sd: &Path) -> Option<String> {
    let text = std::fs::read_to_string(sd.join(CHANNEL_FILE)).ok()?;
    let url = text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#'))?.to_string();
    ["https://", "http://", "file://"].iter().any(|p| url.starts_with(p)).then_some(url)
}

/// The test key a test channel may be signed with (`<data>/update/test-key.pub`, 64 hex digits): only while the card
/// has the channel file beside the data folder, and only for that channel's lists, `file://` lists and update files on
/// the card; never for our own channel. Whoever can write the card can replace the program anyway.
fn test_key(data_dir: &Path) -> Option<[u8; 32]> {
    data_dir.parent().map(|sd| sd.join(CHANNEL_FILE)).filter(|p| p.exists())?;
    let hex = std::fs::read_to_string(data_dir.join("update/test-key.pub")).ok()?;
    let hex = hex.trim();
    if hex.len() != 64 {
        return None;
    }
    let mut k = [0u8; 32];
    for (i, b) in k.iter_mut().enumerate() {
        *b = u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).ok()?;
    }
    Some(k)
}

/// The signed list read: our signature, a `mini` entry for this platform, files the mini may write, sane sizes.
pub fn verify(json: &[u8], sig: &str, local: bool, data_dir: &Path) -> Result<MiniRelease, String> {
    let ours = pocket_ui::signed_data::verify_signed(json, sig, &pocket_ui::signed_data::PUBLIC_KEY);
    let ok = ours.is_ok() || (local && test_key(data_dir).is_some_and(|k| pocket_ui::signed_data::verify_signed(json, sig, &k).is_ok()));
    if !ok {
        return Err("The update list isn't signed by us. Nothing was changed.".into());
    }
    let m: MiniManifest = serde_json::from_slice(json).map_err(|e| format!("update list: {e}"))?;
    let rel = m.mini.ok_or("This update list has nothing for pocket-ui mini.")?;
    if rel.platform != PLATFORM {
        return Err(format!("This update is for {}, not for this handheld. Nothing was changed.", rel.platform));
    }
    if rel.files.is_empty() || !rel.files.iter().any(|f| f.path == "bin/pocket-mini") {
        return Err("The update list names no program. Nothing was changed.".into());
    }
    for f in &rel.files {
        if !allowed_path(&f.path) || f.size > MAX_FILE || f.sha256.len() != 64 || !f.sha256.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(format!("The update list names a file it may not ({}). Nothing was changed.", f.path));
        }
    }
    Ok(rel)
}

/// True when `rel` is an update for a card at `current` (a later version; an older or the same one never).
pub fn offers(rel: &MiniRelease, current: &str) -> bool {
    pocket_ui::update_channel::newer(&rel.version, current)
}

/// The files of `rel` whose bytes differ from the app folder's (missing ones too): what is downloaded.
pub fn plan(rel: &MiniRelease, pak: &Path) -> Vec<FileEntry> {
    rel.files.iter().filter(|f| pocket_ui::signed_data::sha256_file(&pak.join(&f.path)).ok().as_deref() != Some(f.sha256.as_str())).cloned().collect()
}

/// What `open` says when the channel has no list (yet): not an error to show, there is simply no update.
const NOT_PUBLISHED: &str = "not published";

/// A short GET over HTTPS (the list, its signature), or a `file://` path; at most `limit` bytes. `http_ok`: plain http
/// too (only the card's test channel).
pub fn fetch(url: &str, limit: u64, http_ok: bool) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    open(url, http_ok)?.take(limit + 1).read_to_end(&mut out).map_err(|e| net_error(&e.to_string()))?;
    if out.len() as u64 > limit {
        return Err("The update server sent more than expected. Nothing was changed.".into());
    }
    Ok(out)
}

fn net_error(e: &str) -> String {
    if e.contains("certificate") || e.contains("Certificate") || e.contains("NotValidYet") || e.contains("Expired") {
        "The clock looks wrong, so the update server can't be checked. Set it in Allium's settings (Clock), or connect to Wi-Fi once for network time.".into()
    } else {
        format!("Couldn't reach the update server. Check Wi-Fi. ({e})")
    }
}

/// How the mini asks a server. Unless `http_ok`, https counts for every address on the way and not only for the first one:
/// ureq checks it before each connection, so a redirect to plain http is never followed. At most four redirects.
fn builder(http_ok: bool) -> ureq::AgentBuilder {
    ureq::AgentBuilder::new()
        .https_only(!http_ok)
        .timeout_connect(std::time::Duration::from_secs(10))
        .timeout_read(std::time::Duration::from_secs(30))
        .user_agent(concat!("pocket-ui-mini/", env!("CARGO_PKG_VERSION")))
}

fn agent(http_ok: bool) -> ureq::Agent {
    builder(http_ok).build()
}

fn open(url: &str, http_ok: bool) -> Result<Box<dyn Read + Send>, String> {
    if let Some(p) = url.strip_prefix("file://") {
        return std::fs::File::open(p).map(|f| Box::new(f) as Box<dyn Read + Send>).map_err(|e| net_error(&e.to_string()));
    }
    if !url.starts_with("https://") && !(http_ok && url.starts_with("http://")) {
        return Err("The update server sent an address that isn't https. Nothing was changed.".into());
    }
    match agent(http_ok).get(url).call() {
        Ok(r) => Ok(Box::new(r.into_reader())),
        Err(ureq::Error::Status(404, _)) => Err(NOT_PUBLISHED.into()),
        Err(e) => Err(net_error(&e.to_string())),
    }
}

/// Where downloads wait until they are checked and swapped in.
pub fn staging(data_dir: &Path) -> PathBuf {
    data_dir.join("update/staging")
}

/// One file downloaded to `dest` (written as `dest.part`, renamed when its size and checksum are right); `progress`
/// gets the bytes so far.
pub fn download(url: &str, f: &FileEntry, dest: &Path, http_ok: bool, progress: &mut dyn FnMut(u64)) -> Result<(), String> {
    let part = dest.with_extension("part");
    if let Some(d) = part.parent() {
        std::fs::create_dir_all(d).map_err(|e| card_error(&e))?;
    }
    let mut r = open(url, http_ok)?.take(f.size + 1);
    let mut w = std::fs::File::create(&part).map_err(|e| card_error(&e))?;
    let mut hash = <sha2::Sha256 as sha2::Digest>::new();
    let mut buf = vec![0u8; 64 * 1024];
    let mut got = 0u64;
    loop {
        let n = r.read(&mut buf).map_err(|e| net_error(&e.to_string()))?;
        if n == 0 {
            break;
        }
        got += n as u64;
        if got > f.size {
            break;
        }
        sha2::Digest::update(&mut hash, &buf[..n]);
        w.write_all(&buf[..n]).map_err(|e| card_error(&e))?;
        progress(got);
    }
    w.sync_all().map_err(|e| card_error(&e))?;
    drop(w);
    if got != f.size || hex(&sha2::Digest::finalize(hash)) != f.sha256 {
        let _ = std::fs::remove_file(&part);
        return Err(format!("The download of {} is damaged or was changed. Nothing was installed.", f.path));
    }
    std::fs::rename(&part, dest).map_err(|e| card_error(&e))
}

fn card_error(e: &std::io::Error) -> String {
    format!("The update couldn't be saved: the SD card is full or can't be written. Nothing was installed. ({e})")
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The journal's files in `data_dir/update`.
fn journal(data_dir: &Path) -> (PathBuf, PathBuf, PathBuf) {
    let u = data_dir.join("update");
    (u.join("pending.list"), u.join("pending.version"), u.join("pending.swapped"))
}

/// Swaps the checked files (`staged`: entry and its file in staging) into the app folder `pak`, keeping the ones they
/// replace as `.prev`. After this the mini starts its `launch.sh` again and the new version comes up. `die_after` (tests): stops dead after that many files, as a power cut would.
/// Set by `install`: this program swapped an update in, so it is the old version and never confirms it (FAT keeps file
/// times to two seconds only, too coarse to tell alone).
static INSTALLED_HERE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub fn install(version: &str, staged: &[(FileEntry, PathBuf)], pak: &Path, data_dir: &Path, die_after: Option<usize>) -> Result<(), String> {
    let (list, ver, swapped) = journal(data_dir);
    // The program last: a cut before it leaves the old program, which the starter puts back with the rest.
    let mut order: Vec<&(FileEntry, PathBuf)> = staged.iter().collect();
    order.sort_by_key(|(f, _)| f.path == "bin/pocket-mini");
    let names: String = order.iter().map(|(f, _)| format!("{}\n", f.path)).collect();
    // Keep launch.sh reachable for rollback and the binary visible even to older
    // home wrappers. A partial backup must never be covered by a live journal.
    if ver.try_exists().map_err(|e| card_error(&e))? {
        return Err("An update is still pending. Restart mini first.".into());
    }
    for (f, _) in &order {
        let cur = pak.join(&f.path);
        let backup = prev(&cur);
        match std::fs::remove_file(&backup) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(card_error(&e)),
            _ => {}
        }
        if cur.try_exists().map_err(|e| card_error(&e))? {
            std::fs::copy(&cur, &backup).map_err(|e| card_error(&e))?;
            std::fs::File::open(&backup).and_then(|f| f.sync_all()).map_err(|e| card_error(&e))?;
            crate::core::saves::sync_dir(cur.parent().unwrap_or(pak)).map_err(|e| card_error(&e))?;
        }
    }
    write_synced(&list, names.as_bytes())?;
    let _ = std::fs::remove_file(&swapped);
    INSTALLED_HERE.store(true, std::sync::atomic::Ordering::Relaxed);
    write_synced(&ver, format!("{version}\n").as_bytes())?;
    for (i, (f, new)) in order.iter().enumerate() {
        if die_after == Some(i) {
            std::process::abort();
        }
        let cur = pak.join(&f.path);
        if let Some(d) = cur.parent() {
            std::fs::create_dir_all(d).map_err(|e| card_error(&e))?;
        }
        if f.path.starts_with("bin/") || f.path.ends_with(".sh") {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(new, std::fs::Permissions::from_mode(0o755));
        }
        std::fs::rename(new, &cur).map_err(|e| card_error(&e))?;
    }
    write_synced(&swapped, b"ok\n")?;
    crate::log(&format!("update {version}: swapped {} files", staged.len()));
    Ok(())
}

fn prev(p: &Path) -> PathBuf {
    let mut s = p.as_os_str().to_os_string();
    s.push(".prev");
    PathBuf::from(s)
}

fn write_synced(p: &Path, b: &[u8]) -> Result<(), String> {
    if let Some(d) = p.parent() {
        std::fs::create_dir_all(d).map_err(|e| card_error(&e))?;
    }
    let mut f = std::fs::File::create(p).map_err(|e| card_error(&e))?;
    f.write_all(b).and_then(|_| f.sync_all()).map_err(|e| card_error(&e))
}

/// After the first good five seconds of a freshly installed version: its journal removed (the `.prev` files stay as
/// the way back). Returns the version confirmed.
/// Only a program started after the swap (`started`) confirms: the one that installed the update (from the card, at
/// start) has run its good seconds too, but it is the old version.
pub fn confirm(pak: &Path, data_dir: &Path, started: std::time::SystemTime) -> Option<String> {
    if INSTALLED_HERE.load(std::sync::atomic::Ordering::Relaxed) && !cfg!(test) {
        return None;
    }
    let (list, ver, swapped) = journal(data_dir);
    let v = std::fs::read_to_string(&ver).ok()?.trim().to_string();
    let swapped_at = std::fs::metadata(&swapped).and_then(|m| m.modified()).ok()?;
    if swapped_at > started || installed_version(pak) != v {
        return None;
    }
    for p in [&list, &ver, &swapped] {
        let _ = std::fs::remove_file(p);
    }
    let _ = std::fs::remove_dir_all(staging(data_dir));
    Some(v)
}

/// The version the starter went back from (it did not come up), once: read and removed.
pub fn take_rolled_back(data_dir: &Path) -> Option<String> {
    let p = data_dir.join("update/rolled-back");
    let v = std::fs::read_to_string(&p).ok()?.trim().to_string();
    let _ = std::fs::remove_file(&p);
    let _ = std::fs::write(data_dir.join("update/skip-version"), &v);
    Some(v)
}

/// A version not to offer again (it did not start here).
pub fn skipped(data_dir: &Path) -> Option<String> {
    std::fs::read_to_string(data_dir.join("update/skip-version")).ok().map(|v| v.trim().to_string())
}

/// Due for a look: Wi-Fi up and the last look longer ago than `EVERY`.
pub fn due(data_dir: &Path) -> bool {
    let last = std::fs::read_to_string(data_dir.join("update/last-check")).ok().and_then(|s| s.trim().parse::<u64>().ok()).unwrap_or(0);
    pocket_ui::play_time::now_secs().saturating_sub(last) >= EVERY
}

pub fn note_checked(data_dir: &Path) {
    let _ = std::fs::create_dir_all(data_dir.join("update"));
    let _ = std::fs::write(data_dir.join("update/last-check"), pocket_ui::play_time::now_secs().to_string());
}

/// The channel's list and its signature, read and checked; None while the channel has no list (404: nothing
/// published yet, which is no error). `test`: the card's test channel (`test_channel`).
pub fn check(url: &str, data_dir: &Path, test: bool) -> Result<Option<MiniRelease>, String> {
    let json = match fetch(url, MAX_LIST, test) {
        Err(e) if e == NOT_PUBLISHED => return Ok(None),
        r => r?,
    };
    let sig = fetch(&format!("{url}.sig"), 4096, test)?;
    verify(&json, &String::from_utf8_lossy(&sig), test || url.starts_with("file://"), data_dir).map(Some)
}

/// Downloads what changed and swaps it in; `progress(done, total)`.
pub fn update_from(url: &str, rel: &MiniRelease, pak: &Path, data_dir: &Path, test: bool, progress: &mut dyn FnMut(u64, u64)) -> Result<usize, String> {
    let todo = plan(rel, pak);
    let total: u64 = todo.iter().map(|f| f.size).sum();
    let _ = std::fs::remove_dir_all(staging(data_dir));
    let mut done = 0u64;
    let mut staged = Vec::new();
    for f in &todo {
        let dest = staging(data_dir).join(&f.path);
        let base = done;
        download(&pocket_ui::update_channel::resolve(url, &f.url), f, &dest, test, &mut |n| progress(base + n, total))?;
        done += f.size;
        staged.push((f.clone(), dest));
    }
    crate::log(&format!("update {}: downloaded {} of {} files ({} bytes): {}", rel.version, todo.len(), rel.files.len(), total, todo.iter().map(|f| f.path.as_str()).collect::<Vec<_>>().join(", ")));
    install(&rel.version, &staged, pak, data_dir, die_after())?;
    Ok(todo.len())
}

fn die_after() -> Option<usize> {
    std::env::var("POCKET_MINI_UPDATE_DIE_AFTER").ok().and_then(|v| v.parse().ok())
}

/// Update files in the card's top folder (`pocket-ui-mini-update*.zip`), newest name last.
pub fn card_files(sd: &Path) -> Vec<PathBuf> {
    let mut v: Vec<PathBuf> = std::fs::read_dir(sd)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.starts_with("pocket-ui-mini-update") && n.ends_with(".zip")))
        .collect();
    v.sort();
    v
}

/// An update file on the card: its signed list checked, the changed files copied out of it (checked), swapped in.
/// The file is renamed afterwards: `.installed`, or `.refused` with the reason in the log.
pub fn update_from_card(zip: &Path, pak: &Path, data_dir: &Path) -> Result<String, String> {
    let r = card_update(zip, pak, data_dir);
    let to = match &r {
        Ok(_) => "installed",
        Err(_) => "refused",
    };
    let mut done = zip.as_os_str().to_os_string();
    done.push(format!(".{to}"));
    let _ = std::fs::rename(zip, PathBuf::from(done));
    r
}

fn card_update(zip: &Path, pak: &Path, data_dir: &Path) -> Result<String, String> {
    let entries = pocket_ui::archive::stored_entries(zip)?.ok_or("The update file on the card is incomplete (copied only in part?). Nothing was changed.")?;
    let read = |name: &str, limit: u64| -> Result<Vec<u8>, String> {
        let (_, at, n) = entries.iter().find(|(e, _, _)| e == name).ok_or(format!("The update file has no {name}. Nothing was changed."))?;
        if *n > limit {
            return Err(format!("{name} in the update file is too big. Nothing was changed."));
        }
        let mut f = std::fs::File::open(zip).map_err(|e| e.to_string())?;
        std::io::Seek::seek(&mut f, std::io::SeekFrom::Start(*at)).map_err(|e| e.to_string())?;
        let mut b = vec![0u8; *n as usize];
        f.read_exact(&mut b).map_err(|e| e.to_string())?;
        Ok(b)
    };
    let json = read("update.json", MAX_LIST)?;
    let sig = read("update.json.sig", 4096)?;
    let rel = verify(&json, &String::from_utf8_lossy(&sig), true, data_dir)?;
    let current = installed_version(pak);
    if !offers(&rel, &current) {
        return Err(format!("The update file is {}, this card has {current} already. Nothing was changed.", rel.version));
    }
    let todo = plan(&rel, pak);
    let _ = std::fs::remove_dir_all(staging(data_dir));
    let mut staged = Vec::new();
    for f in &todo {
        let dest = staging(data_dir).join(&f.path);
        // Inside the update file a file is `files/<path>` (the list's own address may be a release asset's).
        let inside = format!("files/{}", f.path);
        let (_, at, _) = entries.iter().find(|(e, _, _)| *e == inside || *e == f.url).ok_or(format!("The update file has no {inside}. Nothing was changed."))?;
        let url = format!("file://{}", zip.display());
        // The zip itself as the "server": its bytes from where the entry starts.
        let mut src = std::fs::File::open(zip).map_err(|e| e.to_string())?;
        std::io::Seek::seek(&mut src, std::io::SeekFrom::Start(*at)).map_err(|e| e.to_string())?;
        copy_checked(src, f, &dest).map_err(|e| format!("{e} ({url})"))?;
        staged.push((f.clone(), dest));
    }
    crate::log(&format!("update {} from {}: {} of {} files changed", rel.version, zip.display(), todo.len(), rel.files.len()));
    install(&rel.version, &staged, pak, data_dir, die_after())?;
    Ok(rel.version)
}

fn copy_checked(src: impl Read, f: &FileEntry, dest: &Path) -> Result<(), String> {
    if let Some(d) = dest.parent() {
        std::fs::create_dir_all(d).map_err(|e| card_error(&e))?;
    }
    let mut b = Vec::with_capacity(f.size as usize);
    src.take(f.size).read_to_end(&mut b).map_err(|e| e.to_string())?;
    if b.len() as u64 != f.size || pocket_ui::signed_data::sha256_hex(&b) != f.sha256 {
        return Err(format!("{} in the update file is damaged. Nothing was installed.", f.path));
    }
    std::fs::write(dest, &b).map_err(|e| card_error(&e))
}

#[cfg(test)]
mod tests {
    use super::*;
    use base64::Engine;
    use ed25519_dalek::{Signer, SigningKey};

    fn key() -> SigningKey {
        SigningKey::from_bytes(&[7u8; 32])
    }

    fn sign(json: &[u8]) -> String {
        base64::engine::general_purpose::STANDARD.encode(key().sign(json).to_bytes())
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mini-update-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn trust_test_key(data: &Path) {
        std::fs::create_dir_all(data.join("update")).unwrap();
        std::fs::write(data.parent().unwrap().join(CHANNEL_FILE), "file:///nowhere/update.json\n").unwrap();
        std::fs::write(data.join("update/test-key.pub"), hex(key().verifying_key().as_bytes())).unwrap();
    }

    fn entry(path: &str, bytes: &[u8]) -> FileEntry {
        FileEntry { path: path.into(), sha256: pocket_ui::signed_data::sha256_hex(bytes), size: bytes.len() as u64, url: format!("files/{path}") }
    }

    fn list(version: &str, files: Vec<FileEntry>) -> Vec<u8> {
        serde_json::to_vec(&MiniManifest { format: 1, mini: Some(MiniRelease { version: version.into(), platform: PLATFORM.into(), files, notes: String::new() }) }).unwrap()
    }

    #[test]
    fn only_our_signature_counts_and_a_test_key_only_for_local_lists() {
        let data = dir("sig");
        let json = list("0.2.1", vec![entry("bin/pocket-mini", b"new")]);
        let sig = sign(&json);
        assert!(verify(&json, &sig, true, &data).is_err(), "the test key is not trusted until the card says so");
        trust_test_key(&data);
        assert!(verify(&json, &sig, true, &data).is_ok());
        assert!(verify(&json, &sig, false, &data).is_err(), "the network channel: our store key only");
        let mut changed = json.clone();
        changed[20] ^= 1;
        assert!(verify(&changed, &sig, true, &data).is_err(), "a changed list");
        assert!(verify(&json, &sig[..sig.len() - 8], true, &data).is_err(), "a cut-off signature");
        assert!(verify(&json[..json.len() - 5], &sig, true, &data).is_err(), "a cut-off list");
        assert!(verify(&json, "not base64 !", true, &data).is_err());
    }

    #[test]
    fn linux_and_mini_lists_never_cross() {
        let data = dir("cross");
        trust_test_key(&data);
        // A Linux list (app/os) read by the mini: nothing for it.
        let linux = br#"{"format":1,"app":{"version":"0.6.0","url":"pocket-ui-0.6.0.tar.gz","sha256":"00","size":1}}"#;
        assert!(verify(linux, &sign(linux), true, &data).unwrap_err().contains("nothing for pocket-ui mini"));
        // The mini's list read by the big pocket-ui's own reader: no app, no OS to install.
        let mini = list("0.2.1", vec![entry("bin/pocket-mini", b"new")]);
        let k = key().verifying_key().to_bytes();
        let m = pocket_ui::update_channel::parse_manifest(&mini, &sign(&mini), &k).unwrap();
        assert!(m.app.is_none() && m.os.is_none());
        // Another platform's mini entry.
        let other = serde_json::to_vec(&serde_json::json!({"format":1,"mini":{"version":"0.2.1","platform":"rg35xx-aarch64","files":[entry("bin/pocket-mini", b"x")]}})).unwrap();
        assert!(verify(&other, &sign(&other), true, &data).is_err());
    }

    /// A one-shot HTTP server on the loopback answering every request with `status` and `body`.
    fn serve_once(status: &str, body: &'static [u8], n: usize) -> String {
        use std::io::{BufRead, BufReader};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = l.local_addr().unwrap().port();
        let status = status.to_string();
        std::thread::spawn(move || {
            for s in l.incoming().take(n).flatten() {
                let mut r = BufReader::new(s.try_clone().unwrap());
                let mut line = String::new();
                while r.read_line(&mut line).is_ok_and(|n| n > 2) {
                    line.clear();
                }
                let mut s = s;
                let _ = write!(s, "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len());
                let _ = s.write_all(body);
            }
        });
        format!("http://127.0.0.1:{port}/mini/update.json")
    }

    /// A loopback server for redirects: `/hop/N` sends the caller on to `/hop/N-1` (307 and 302 in turn), `/hop/0` serves
    /// `body`, and `/to?URL` redirects to that address. Returns its host and port and the paths asked for so far.
    fn redirecting(body: &'static [u8]) -> (String, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use std::io::{BufRead, BufReader};
        let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let host = l.local_addr().unwrap().to_string();
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let (here, log) = (host.clone(), asked.clone());
        std::thread::spawn(move || {
            for mut s in l.incoming().flatten() {
                let mut r = BufReader::new(s.try_clone().unwrap());
                let (mut first, mut line) = (String::new(), String::new());
                while r.read_line(&mut line).is_ok_and(|n| n > 2) {
                    if first.is_empty() {
                        first = line.clone();
                    }
                    line.clear();
                }
                let path = first.split(' ').nth(1).unwrap_or("").to_string();
                log.lock().unwrap().push(path.clone());
                let hop = path.strip_prefix("/hop/").and_then(|n| n.parse::<u32>().ok()).unwrap_or(0);
                let to = path.strip_prefix("/to?").map(String::from).or((hop > 0).then(|| format!("http://{here}/hop/{}", hop.saturating_sub(1))));
                let _ = match to {
                    Some(to) => {
                        let status = if hop % 2 == 0 { "307 Temporary Redirect" } else { "302 Found" };
                        write!(s, "HTTP/1.1 {status}\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n")
                    }
                    None => write!(s, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", body.len()).and_then(|()| s.write_all(body)),
                };
            }
        });
        (host, asked)
    }

    /// The website sends the mini on to the release, the release to its download host: two redirects. Up to four are followed.
    #[test]
    fn a_download_follows_up_to_four_redirects_and_never_a_fifth() {
        let d = dir("redirects");
        let new = entry("bin/pocket-mini", b"the new program");
        for hops in [2, 4] {
            let (host, asked) = redirecting(b"the new program");
            let dest = d.join(format!("after-{hops}"));
            download(&format!("http://{host}/hop/{hops}"), &new, &dest, true, &mut |_| {}).unwrap_or_else(|e| panic!("{hops} redirects: {e}"));
            assert_eq!(std::fs::read(&dest).unwrap(), b"the new program");
            assert_eq!(*asked.lock().unwrap(), (0..=hops).rev().map(|n| format!("/hop/{n}")).collect::<Vec<_>>());
        }
        let (host, asked) = redirecting(b"the new program");
        let dest = d.join("after-5");
        assert!(download(&format!("http://{host}/hop/5"), &new, &dest, true, &mut |_| {}).is_err(), "a fifth redirect");
        assert!(!dest.exists());
        assert!(!asked.lock().unwrap().contains(&"/hop/0".to_string()), "the sixth address is never asked: {asked:?}");
    }

    /// Passes the stream through unchanged: the first address counts as https without a certificate.
    struct PlainAsTls;
    impl ureq::TlsConnector for PlainAsTls {
        fn connect(&self, _: &str, io: Box<dyn ureq::ReadWrite>) -> Result<Box<dyn ureq::ReadWrite>, ureq::Error> {
            Ok(io)
        }
    }

    #[test]
    fn plain_http_is_refused_at_the_first_address() {
        let (host, asked) = redirecting(b"tampered");
        assert!(agent(false).get(&format!("http://{host}/hop/0")).call().is_err());
        assert!(asked.lock().unwrap().is_empty(), "no request over plain http: {asked:?}");
    }

    #[test]
    fn plain_http_is_refused_after_a_redirect_from_https() {
        let (host, asked) = redirecting(b"tampered");
        let (secure, first) = redirecting(b"");
        let shipped = builder(false).tls_connector(std::sync::Arc::new(PlainAsTls)).build();
        assert!(shipped.get(&format!("https://{secure}/to?http://{host}/hop/0")).call().is_err());
        assert_eq!(first.lock().unwrap().len(), 1, "the https address was asked");
        assert!(asked.lock().unwrap().is_empty(), "no request over plain http: {asked:?}");
    }

    #[test]
    fn a_channel_with_no_list_yet_means_no_update_never_an_error() {
        let d = dir("404");
        let data = d.join("data");
        // Our own channel before anything is published: 404. (Over plain http here, as the test channel may be.)
        let url = serve_once("404 Not Found", b"not found", 1);
        assert_eq!(check(&url, &data, true), Ok(None));
        // A server error stays an error.
        let url = serve_once("500 Internal Server Error", b"oops", 1);
        assert!(check(&url, &data, true).is_err());
    }

    #[test]
    fn the_test_key_and_plain_http_count_only_with_the_cards_channel_file() {
        let d = dir("channel");
        let data = d.join("data");
        std::fs::create_dir_all(data.join("update")).unwrap();
        std::fs::write(data.join("update/test-key.pub"), hex(key().verifying_key().as_bytes())).unwrap();
        let json = list("0.2.3", vec![entry("bin/pocket-mini", b"new")]);
        let sig = sign(&json);
        assert!(verify(&json, &sig, true, &data).is_err(), "a test key alone, without the channel file: not trusted");
        assert_eq!(test_channel(&d), None);
        assert!(fetch("http://127.0.0.1:9/mini/update.json", 10, false).unwrap_err().contains("isn't https"), "plain http: never for our channel");
        std::fs::write(d.join(CHANNEL_FILE), "# test channel\nhttp://192.0.2.10:8790/mini/update.json\n").unwrap();
        assert_eq!(test_channel(&d).as_deref(), Some("http://192.0.2.10:8790/mini/update.json"));
        assert!(verify(&json, &sig, true, &data).is_ok());
        assert!(verify(&json, &sig, false, &data).is_err(), "still never for our own channel");
        std::fs::write(d.join(CHANNEL_FILE), "ftp://x/update.json\n").unwrap();
        assert_eq!(test_channel(&d), None, "only http(s) and file addresses");
    }

    #[test]
    fn a_list_may_write_only_the_app_folders_own_files() {
        let data = dir("paths");
        trust_test_key(&data);
        for bad in ["../.allium/bin/allium-launcher", "/etc/profile", "config.sh", "bin/../../x", "Roms/GBA/x.gba"] {
            let json = list("0.2.1", vec![entry("bin/pocket-mini", b"p"), entry(bad, b"x")]);
            assert!(verify(&json, &sign(&json), true, &data).is_err(), "{bad}");
        }
        let json = list("0.2.1", vec![entry("launch.sh", b"w")]);
        assert!(verify(&json, &sign(&json), true, &data).is_err(), "no program");
    }

    #[test]
    fn an_older_or_the_same_version_is_never_offered() {
        let rel = MiniRelease { version: "0.2.0".into(), platform: PLATFORM.into(), files: vec![], notes: String::new() };
        assert!(!offers(&rel, "0.2.0"));
        assert!(!offers(&rel, "0.2.1"));
        assert!(offers(&MiniRelease { version: "0.10.0".into(), ..rel }, "0.9.3"));
    }

    fn pak_with(d: &Path, files: &[(&str, &[u8])]) -> PathBuf {
        let pak = d.join("Apps/pocket-ui mini.pak");
        for (p, b) in files {
            let f = pak.join(p);
            std::fs::create_dir_all(f.parent().unwrap()).unwrap();
            std::fs::write(f, b).unwrap();
        }
        pak
    }

    #[test]
    fn rc5_failed_starter_replacement_keeps_the_rollback_entry_point() {
        let sd = dir("starter");
        let data = sd.join(".pocket-mini");
        let pak = pak_with(&sd, &[("launch.sh", b"old starter")]);
        let staged = [(entry("launch.sh", b"new"), sd.join("missing"))];
        assert!(install("0.9.5", &staged, &pak, &data, None).is_err());
        assert_eq!(std::fs::read(pak.join("launch.sh")).unwrap(), b"old starter");
    }

    #[test]
    fn rc4_launch_recovers_a_missing_binary_from_the_configured_update_folder() {
        use std::os::unix::fs::PermissionsExt;
        for shell in ["/bin/sh", "/bin/bash", "/usr/bin/busybox"].into_iter().filter(|s| Path::new(s).exists()) {
            let sd = dir("rollback");
            let data = sd.join("My Data/mini");
            let bin = "bin/pocket-mini";
            let pak = pak_with(&sd, &[
                (bin, b"#!/bin/sh\necho old >\"$POCKET_MINI_DATA/ran\"\n"),
                ("config.sh", b"export POCKET_MINI_DATA=\"$ALLIUM_SD_ROOT/My Data/mini\"\n"),
            ]);
            std::fs::set_permissions(pak.join(bin), std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/pak/app/launch.sh"), pak.join("launch.sh")).unwrap();
            // A failed replacement leaves the current program and its backup available.
            let staged = [(entry(bin, b"new"), sd.join("missing"))];
            assert!(install("0.9.5", &staged, &pak, &data, None).is_err());
            assert_eq!(std::fs::read(pak.join(bin)).unwrap(), std::fs::read(pak.join("bin/pocket-mini.prev")).unwrap());
            // Reproduce a card interrupted between the two renames of an older updater.
            std::fs::remove_file(pak.join(bin)).unwrap();
            let mut command = std::process::Command::new(shell);
            if shell.ends_with("busybox") { command.arg("sh"); }
            let status = command.arg(pak.join("launch.sh"))
                .env("ALLIUM_SD_ROOT", &sd).env("POCKET_MINI_TMP", &sd).env_remove("POCKET_MINI_DATA")
                .status().unwrap();
            assert!(status.success(), "{shell}");
            assert_eq!(std::fs::read(data.join("ran")).unwrap(), b"old\n");
            assert_eq!(std::fs::read(data.join("update/rolled-back")).unwrap(), b"0.9.5\n");
            assert!(!data.join("update/pending.version").exists());
        }
    }

    #[test]
    fn only_the_changed_files_are_downloaded_checked_and_swapped_the_old_kept() {
        let d = dir("swap");
        let data = d.join("data");
        let pak = pak_with(&d, &[("bin/pocket-mini", b"old program"), ("launch.sh", b"same"), ("VERSION", b"0.2.0 a")]);
        let server = d.join("server");
        let files = [("bin/pocket-mini", &b"new program"[..]), ("launch.sh", b"same"), ("VERSION", b"0.2.1 b")];
        for (p, b) in files {
            std::fs::create_dir_all(server.join("files").join(p).parent().unwrap()).unwrap();
            std::fs::write(server.join("files").join(p), b).unwrap();
        }
        let rel = MiniRelease { version: "0.2.1".into(), platform: PLATFORM.into(), files: files.iter().map(|(p, b)| entry(p, b)).collect(), notes: String::new() };
        let todo = plan(&rel, &pak);
        assert_eq!(todo.iter().map(|f| f.path.as_str()).collect::<Vec<_>>(), ["bin/pocket-mini", "VERSION"], "the unchanged starter is not downloaded");
        let url = format!("file://{}/update.json", server.display());
        let mut last = 0;
        let n = update_from(&url, &rel, &pak, &data, false, &mut |done, total| {
            assert!(done <= total);
            last = done;
        })
        .unwrap();
        assert_eq!(n, 2);
        assert_eq!(last, b"new program".len() as u64 + 7);
        assert_eq!(std::fs::read(pak.join("bin/pocket-mini")).unwrap(), b"new program");
        assert_eq!(std::fs::read(pak.join("bin/pocket-mini.prev")).unwrap(), b"old program", "the version before is kept");
        assert!(!pak.join("launch.sh.prev").exists());
        assert_eq!(installed_version(&pak), "0.2.1");
        // The program that installed it is the old one: it never confirms its own update.
        let before = std::time::SystemTime::now() - std::time::Duration::from_secs(60);
        assert_eq!(confirm(&pak, &data, before), None, "started before the swap");
        assert!(data.join("update/pending.version").exists());
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(confirm(&pak, &data, std::time::SystemTime::now()).as_deref(), Some("0.2.1"));
        assert!(!data.join("update/pending.version").exists(), "confirmed: the journal is gone");
        assert!(pak.join("bin/pocket-mini.prev").exists(), "the way back stays");
    }

    #[test]
    fn a_damaged_or_cut_off_download_changes_nothing() {
        let d = dir("damaged");
        let data = d.join("data");
        let pak = pak_with(&d, &[("bin/pocket-mini", b"old program"), ("VERSION", b"0.2.0 a")]);
        let server = d.join("server/files/bin");
        std::fs::create_dir_all(&server).unwrap();
        std::fs::write(server.join("pocket-mini"), b"new progr").unwrap(); // cut off
        let rel = MiniRelease { version: "0.2.1".into(), platform: PLATFORM.into(), files: vec![entry("bin/pocket-mini", b"new program")], notes: String::new() };
        let url = format!("file://{}/update.json", d.join("server").display());
        assert!(update_from(&url, &rel, &pak, &data, false, &mut |_, _| {}).unwrap_err().contains("damaged"));
        std::fs::write(server.join("pocket-mini"), b"new progrAM").unwrap(); // same size, other bytes
        assert!(update_from(&url, &rel, &pak, &data, false, &mut |_, _| {}).unwrap_err().contains("damaged"));
        assert_eq!(std::fs::read(pak.join("bin/pocket-mini")).unwrap(), b"old program");
        assert!(!data.join("update/pending.version").exists(), "nothing was started");
        // No network: the server is not there.
        let gone = format!("file://{}/update.json", d.join("nowhere").display());
        assert!(check(&gone, &data, false).unwrap_err().contains("Couldn't reach"));
        assert!(check("http://pocketui.xyz/updates/mini/update.json", &data, false).unwrap_err().contains("isn't https"));
    }

    #[test]
    fn an_update_file_on_the_card_installs_the_same_way_and_a_bad_one_is_refused() {
        let d = dir("card");
        let data = d.join("data");
        trust_test_key(&data);
        let pak = pak_with(&d, &[("bin/pocket-mini", b"old program"), ("VERSION", b"0.2.0 a")]);
        let files = [("bin/pocket-mini", &b"new program"[..]), ("VERSION", &b"0.2.1 b"[..])];
        // The list names the files where the channel keeps them (release assets); inside the file they are files/<path>.
        let json = list("0.2.1", files.iter().map(|(p, b)| FileEntry { url: format!("https://example.com/r/mini-0.2.1-{}", p.replace('/', "-")), ..entry(p, b) }).collect());
        let make = |name: &str, sig: &str| {
            let p = d.join(name);
            let mut z = zip_stored(&p);
            z.add("update.json", &json);
            z.add("update.json.sig", sig.as_bytes());
            for (path, b) in files {
                z.add(&format!("files/{path}"), b);
            }
            z.finish();
            p
        };
        let bad = make("pocket-ui-mini-update-bad.zip", &sign(b"something else"));
        assert!(update_from_card(&bad, &pak, &data).unwrap_err().contains("isn't signed"));
        assert!(d.join("pocket-ui-mini-update-bad.zip.refused").exists());
        let good = make("pocket-ui-mini-update-0.2.1.zip", &sign(&json));
        assert_eq!(card_files(&d), vec![good.clone()]);
        assert_eq!(update_from_card(&good, &pak, &data).unwrap(), "0.2.1");
        assert_eq!(std::fs::read(pak.join("bin/pocket-mini")).unwrap(), b"new program");
        assert!(d.join("pocket-ui-mini-update-0.2.1.zip.installed").exists());
        // The same file again: this card has it already.
        let again = make("pocket-ui-mini-update-0.2.1-again.zip", &sign(&json));
        assert!(update_from_card(&again, &pak, &data).unwrap_err().contains("already"));
    }

    /// A minimal zip writer with stored entries (the release tool's format), for the tests.
    struct ZipStored {
        f: std::fs::File,
        dir: Vec<u8>,
        at: u32,
        n: u16,
    }
    fn zip_stored(p: &Path) -> ZipStored {
        ZipStored { f: std::fs::File::create(p).unwrap(), dir: Vec::new(), at: 0, n: 0 }
    }
    impl ZipStored {
        fn add(&mut self, name: &str, b: &[u8]) {
            let crc = crc32(b);
            let mut h = Vec::new();
            h.extend_from_slice(b"PK\x03\x04\x14\0\0\0\0\0\0\0\0\0");
            h.extend_from_slice(&crc.to_le_bytes());
            h.extend_from_slice(&(b.len() as u32).to_le_bytes());
            h.extend_from_slice(&(b.len() as u32).to_le_bytes());
            h.extend_from_slice(&(name.len() as u16).to_le_bytes());
            h.extend_from_slice(&0u16.to_le_bytes());
            h.extend_from_slice(name.as_bytes());
            self.f.write_all(&h).unwrap();
            self.f.write_all(b).unwrap();
            let mut c = Vec::new();
            c.extend_from_slice(b"PK\x01\x02\x14\0\x14\0\0\0\0\0\0\0\0\0");
            c.extend_from_slice(&crc.to_le_bytes());
            c.extend_from_slice(&(b.len() as u32).to_le_bytes());
            c.extend_from_slice(&(b.len() as u32).to_le_bytes());
            c.extend_from_slice(&(name.len() as u16).to_le_bytes());
            c.extend_from_slice(&[0u8; 12]);
            c.extend_from_slice(&self.at.to_le_bytes());
            c.extend_from_slice(name.as_bytes());
            self.dir.extend_from_slice(&c);
            self.at += (h.len() + b.len()) as u32;
            self.n += 1;
        }
        fn finish(mut self) {
            let mut e = Vec::new();
            e.extend_from_slice(b"PK\x05\x06\0\0\0\0");
            e.extend_from_slice(&self.n.to_le_bytes());
            e.extend_from_slice(&self.n.to_le_bytes());
            e.extend_from_slice(&(self.dir.len() as u32).to_le_bytes());
            e.extend_from_slice(&self.at.to_le_bytes());
            e.extend_from_slice(&0u16.to_le_bytes());
            let dir = std::mem::take(&mut self.dir);
            self.f.write_all(&dir).unwrap();
            self.f.write_all(&e).unwrap();
        }
    }
    fn crc32(b: &[u8]) -> u32 {
        let mut c = !0u32;
        for &x in b {
            c ^= x as u32;
            for _ in 0..8 {
                c = if c & 1 != 0 { (c >> 1) ^ 0xEDB8_8320 } else { c >> 1 };
            }
        }
        !c
    }
}
