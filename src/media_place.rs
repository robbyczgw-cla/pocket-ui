//! Where the artwork pocket-ui downloads is kept: box art and custom covers, screenshots and title screens, ScreenScraper's
//! other pictures, the consoles' logos and the manuals' pages ([`folders`]). They stay in the data folder unless Android's
//! Settings › Games › Artwork storage puts them on a removable card (`app_media_place`): the pictures of a big library can
//! take several GB, too much for a handheld's small internal storage. Saves, save states, settings, logins and every
//! index stay in the data folder.
//!
//! * **One place to ask.** Every path to a picture starts at [`dir`]`(data_dir)`: the data folder itself, or the
//!   [`CARD_FOLDER`] on the card registered for that data folder ([`use_card`]). A data folder nobody registered (Linux,
//!   tests, Android with Internal storage) answers itself, so nothing changes there.
//! * **A card that is out.** While the card is not there (taken out, not mounted yet), [`dir`] answers a path below a
//!   plain file in the data folder ([`OFFLINE_MARK`]): nothing is found there, so the shelf shows its placeholders, and
//!   nothing can be written there, so no download fills internal storage behind the player's back ([`writable`]). When
//!   the card is back, its pictures show again. The look is kept for [`RECHECK`], so a shelf full of covers costs one
//!   look at the card, not one per cover.
//! * **Moving.** [`move_media`] copies every picture file, reads each copy back and compares it, and only then is the
//!   place switched and the originals removed ([`remove_moved`]). Too little room, a failed write or a stop leaves the
//!   old place as it was and takes away only the copies this move made.
//! * **Safe paths.** Only regular files inside [`folders`] are moved, never a link or what a link points to; nothing is
//!   written through a link, and only files a move copied are ever removed. The card's folder is pocket-ui's own: no
//!   other file on the card is touched.

use std::io::{self, Read, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, OnceLock, RwLock};
use std::time::{Duration, Instant};

/// The folder on a card that holds the artwork: beside the player's games, plainly named, and kept when the app is removed
/// (downloaded pictures count against ScreenScraper's daily quota; a new install can use them again).
pub const CARD_FOLDER: &str = "pocket-ui-media";
/// Where the choice is kept, in the data folder.
pub const PREFS_FILE: &str = "media-place.json";
/// The plain file a missing card's paths start below (see the module's notes).
pub const OFFLINE_MARK: &str = ".media-card-missing";
/// How long a look at the card counts.
pub const RECHECK: Duration = Duration::from_secs(2);
/// Room kept free on the target beside the artwork itself.
pub const RESERVE: u64 = 64 << 20;
/// Tells Android's gallery not to list the box art as photos.
const NO_MEDIA: &str = ".nomedia";

/// The folders under the data folder that hold artwork: the downloaders' picture caches (with the player's own covers in
/// `covers/.custom`), the consoles' logos (`media::system_spine`: the player's own, and ScreenScraper's in `cache` inside)
/// and the manuals' pages.
pub fn folders() -> Vec<&'static str> {
    let mut f: Vec<&'static str> = vec!["covers", "snaps", "titles", "boxbacks", "boxsides", "boxtextures", "supports", "supporttextures", "maps", "manuals", crate::media::system_spine::FOLDER];
    f.sort_unstable();
    f
}

struct Place {
    data: PathBuf,
    card: PathBuf,
    media: PathBuf,
    /// When the card was last looked at (milliseconds since the first look, plus one; 0: never).
    checked: AtomicU64,
    here: AtomicBool,
}

static PLACES: RwLock<Vec<Arc<Place>>> = RwLock::new(Vec::new());
/// Any place registered at all: the common case (none) costs no lock.
static ANY: AtomicBool = AtomicBool::new(false);
/// A move is on its way: no download writes meanwhile ([`writable`]).
static MOVING: AtomicU64 = AtomicU64::new(0);

fn now_ms() -> u64 {
    static START: OnceLock<Instant> = OnceLock::new();
    START.get_or_init(Instant::now).elapsed().as_millis() as u64 + 1
}

fn place(data: &Path) -> Option<Arc<Place>> {
    if !ANY.load(Ordering::Acquire) {
        return None;
    }
    PLACES.read().unwrap_or_else(|p| p.into_inner()).iter().find(|p| p.data == data).cloned()
}

/// The artwork of `data` is kept in `card`'s [`CARD_FOLDER`] from now on.
pub fn use_card(data: &Path, card: &Path) {
    let mut places = PLACES.write().unwrap_or_else(|p| p.into_inner());
    places.retain(|p| p.data != data);
    places.push(Arc::new(Place {
        data: data.to_path_buf(),
        card: card.to_path_buf(),
        media: card.join(CARD_FOLDER),
        checked: AtomicU64::new(0),
        here: AtomicBool::new(false),
    }));
    ANY.store(true, Ordering::Release);
}

/// The artwork of `data` is kept in `data` itself again.
pub fn use_internal(data: &Path) {
    let mut places = PLACES.write().unwrap_or_else(|p| p.into_inner());
    places.retain(|p| p.data != data);
    ANY.store(!places.is_empty(), Ordering::Release);
    drop(places);
    let mark = data.join(OFFLINE_MARK);
    if std::fs::symlink_metadata(&mark).is_ok_and(|m| m.is_file()) {
        let _ = std::fs::remove_file(mark);
    }
}

/// Forgets the last look at the card, so the next [`dir`] looks again (the card came back, the page opened).
pub fn recheck(data: &Path) {
    if let Some(p) = place(data) {
        p.checked.store(0, Ordering::Relaxed);
    }
}

/// A real folder, not a link to one.
fn real_dir(p: &Path) -> bool {
    std::fs::symlink_metadata(p).is_ok_and(|m| m.file_type().is_dir())
}

/// The card is mounted and its folder, if there yet, is a real folder.
pub fn card_here(card: &Path) -> bool {
    real_dir(card)
        && match std::fs::symlink_metadata(card.join(CARD_FOLDER)) {
            Ok(m) => m.file_type().is_dir(),
            Err(e) => e.kind() == io::ErrorKind::NotFound,
        }
}

fn here(p: &Place) -> bool {
    let now = now_ms();
    let at = p.checked.load(Ordering::Relaxed);
    if at != 0 && now.saturating_sub(at) < RECHECK.as_millis() as u64 {
        return p.here.load(Ordering::Relaxed);
    }
    let here = card_here(&p.card);
    p.here.store(here, Ordering::Relaxed);
    p.checked.store(now, Ordering::Relaxed);
    here
}

/// Where the artwork of `data` stands now.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum State {
    Internal,
    /// On a card: its folder, and whether the card is there.
    Card { media: PathBuf, here: bool },
}

pub fn state(data: &Path) -> State {
    match place(data) {
        None => State::Internal,
        Some(p) => State::Card { media: p.media.clone(), here: here(&p) },
    }
}

/// The folder the artwork folders of `data` are in (see the module's notes).
pub fn dir(data: &Path) -> PathBuf {
    match place(data) {
        None => data.to_path_buf(),
        Some(p) if here(&p) => p.media.clone(),
        Some(_) => offline(data),
    }
}

/// A path below a plain file: found nowhere, and no folder can be made there.
fn offline(data: &Path) -> PathBuf {
    let mark = data.join(OFFLINE_MARK);
    match std::fs::symlink_metadata(&mark) {
        Ok(m) if m.is_file() => {}
        Ok(m) => {
            // Something else under its name (an empty folder, a link): only an empty folder or a link is taken away.
            let _ = if m.is_dir() { std::fs::remove_dir(&mark) } else { std::fs::remove_file(&mark) };
            let _ = std::fs::write(&mark, b"The artwork card is not here.\n");
        }
        Err(_) => {
            let _ = std::fs::write(&mark, b"The artwork card is not here.\n");
        }
    }
    mark.join("media")
}

/// Downloads of artwork may write now: no move is on its way and the place is there.
pub fn writable(data: &Path) -> bool {
    MOVING.load(Ordering::Acquire) == 0 && !matches!(state(data), State::Card { here: false, .. })
}

/// A move is on its way while this lives ([`writable`] says no).
pub struct Moving(());

impl Moving {
    pub fn start() -> Moving {
        MOVING.fetch_add(1, Ordering::AcqRel);
        Moving(())
    }
}

impl Drop for Moving {
    fn drop(&mut self) {
        MOVING.fetch_sub(1, Ordering::AcqRel);
    }
}

/// The saved choice: the card by its volume name under `/storage` or, mounted elsewhere, by its whole path
/// (`android_volumes::id`); none for Internal storage.
#[derive(Clone, Debug, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(default)]
pub struct Prefs {
    pub card: Option<String>,
}

impl Prefs {
    pub fn load(data: &Path) -> Prefs {
        let p: Prefs = std::fs::read_to_string(data.join(PREFS_FILE)).ok().and_then(|s| serde_json::from_str(&s).ok()).unwrap_or_default();
        Prefs { card: p.card.filter(|c| crate::android_volumes::id_ok(c)) }
    }

    pub fn save(&self, data: &Path) -> io::Result<()> {
        let json = serde_json::to_string(self).map_err(io::Error::other)?;
        crate::fsutil::write_atomic(&data.join(PREFS_FILE), json.as_bytes())?;
        // The originals go once the choice is kept: its rename has to be on the disk too, not only in memory.
        crate::fsutil::sync_dir_checked(data)
    }
}

/// Registers the saved choice of `data` (at the start): the card's folder is `<storage>/<volume>/pocket-ui-media`, or
/// `<path>/pocket-ui-media` for a card saved by its whole path.
pub fn activate(data: &Path, storage: &Path) -> Prefs {
    let prefs = Prefs::load(data);
    match &prefs.card {
        Some(card) => use_card(data, &storage.join(card)),
        None => use_internal(data),
    }
    prefs
}

/// A removable card under `storage` that can hold the artwork.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Card {
    /// The volume's name under `/storage`, or its whole path when it is mounted elsewhere.
    pub id: String,
    pub root: PathBuf,
}

/// The cards that can hold the artwork: those under `storage` (`/storage`), FAT, exFAT, ext4 and NTFS, and every
/// removable volume Android reports, but not another system's partition on a dual-boot handheld, and never a link (`self`,
/// `emulated`'s own links).
pub fn cards(storage: &Path) -> Vec<Card> {
    cards_with(storage, &crate::android_volumes::reported())
}

/// [`cards`] with the volumes Android `reported`.
pub fn cards_with(storage: &Path, reported: &[PathBuf]) -> Vec<Card> {
    crate::android_volumes::merged(storage, reported)
        .into_iter()
        .filter_map(|root| Some(Card { id: crate::android_volumes::id(storage, &root)?, root }))
        .collect()
}

/// The artwork files under `root`: their paths inside it and their sizes. Only regular files in [`folders`]; links,
/// and folders behind links, are left out. A place that can't be read whole is an error, never a smaller library: `root`
/// itself missing or no folder (a card taken out), or a folder or entry that can't be listed (EIO, no permission). Only a
/// folder of [`folders`] that isn't there is no error (nothing of that kind yet).
pub fn inventory(root: &Path) -> io::Result<(Vec<(PathBuf, u64)>, u64)> {
    if !std::fs::symlink_metadata(root)?.file_type().is_dir() {
        return Err(io::Error::other(format!("{} is not a folder", root.display())));
    }
    let mut files = Vec::new();
    let mut total = 0;
    for folder in folders() {
        let mut stack = vec![PathBuf::from(folder)];
        while let Some(rel) = stack.pop() {
            let meta = match std::fs::symlink_metadata(root.join(&rel)) {
                Ok(m) => m,
                Err(e) if e.kind() == io::ErrorKind::NotFound && rel.as_os_str() == folder => continue,
                Err(e) => return Err(e),
            };
            if !meta.file_type().is_dir() {
                continue;
            }
            for e in list(&root.join(&rel))? {
                let e = e?;
                let t = e.file_type()?;
                let child = rel.join(e.file_name());
                if t.is_dir() {
                    stack.push(child);
                } else if t.is_file() && !is_part(&child) {
                    let len = e.metadata()?.len();
                    total += len;
                    files.push((child, len));
                }
            }
        }
    }
    files.sort();
    Ok((files, total))
}

#[cfg(test)]
thread_local! {
    /// Tests: listing a folder whose path ends with this fails with EIO, as on a card that went bad.
    static LIST_FAILS: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

fn list(dir: &Path) -> io::Result<std::fs::ReadDir> {
    #[cfg(test)]
    if LIST_FAILS.with_borrow(|f| f.as_ref().is_some_and(|f| dir.ends_with(f))) {
        return Err(io::Error::from_raw_os_error(libc::EIO));
    }
    std::fs::read_dir(dir)
}

/// The total size of the artwork under `root` (a thread: a big library has many files). A place not made yet holds
/// nothing; None when it can't be read.
pub fn size(root: &Path) -> Option<u64> {
    if std::fs::symlink_metadata(root).is_err_and(|e| e.kind() == io::ErrorKind::NotFound) {
        return Some(0);
    }
    inventory(root).ok().map(|i| i.1)
}

fn is_part(rel: &Path) -> bool {
    rel.extension().is_some_and(|e| e == "media-part")
}

/// Bytes free on the file system that holds `path`.
pub fn free_bytes(path: &Path) -> Option<u64> {
    let c = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
    // SAFETY: statvfs only writes into the struct we pass.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    (unsafe { libc::statvfs(c.as_ptr(), &mut st) } == 0).then(|| st.f_bavail as u64 * st.f_frsize as u64)
}

#[cfg(test)]
thread_local! {
    /// Tests: the free room the target reports (a nearly full card).
    static FREE_ROOM: std::cell::Cell<Option<u64>> = const { std::cell::Cell::new(None) };
}

fn free_on(to: &Path) -> u64 {
    #[cfg(test)]
    if let Some(free) = FREE_ROOM.get() {
        return free;
    }
    free_bytes(to).unwrap_or(0)
}

/// Why a move did not happen. Every one of them leaves the old place as it was.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum MoveError {
    /// The target has `free` bytes, the artwork and the reserve need `need`.
    NoRoom { need: u64, free: u64 },
    /// The player stopped it.
    Stopped,
    /// The two places are the same folder, one is inside the other, or a link is on the way.
    Unsafe,
    /// Reading, writing or checking a copy failed.
    Failed(String),
}

/// What a move copied: the files (inside the folders) and their bytes.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Moved {
    pub files: Vec<PathBuf>,
    pub bytes: u64,
}

/// `path` with every link resolved as far as it exists, the rest as written.
fn resolved(path: &Path) -> PathBuf {
    let mut rest = Vec::new();
    let mut at = path.to_path_buf();
    loop {
        if let Ok(c) = std::fs::canonicalize(&at) {
            return rest.iter().rev().fold(c, |p, n: &std::ffi::OsString| p.join(n));
        }
        match (at.file_name().map(|n| n.to_os_string()), at.parent()) {
            (Some(n), Some(parent)) => {
                rest.push(n);
                at = parent.to_path_buf();
            }
            _ => return path.to_path_buf(),
        }
    }
}

/// Makes `dir` (inside `root`) folder by folder, refusing any link on the way; returns the folders it made.
fn make_dirs(root: &Path, dir: &Path, made: &mut Vec<PathBuf>) -> io::Result<()> {
    let rel = dir.strip_prefix(root).map_err(|_| io::Error::other("outside the target"))?;
    let mut at = root.to_path_buf();
    for c in rel.components() {
        let Component::Normal(name) = c else { return Err(io::Error::other("not a plain path")) };
        at.push(name);
        match std::fs::symlink_metadata(&at) {
            Ok(m) if m.file_type().is_dir() => {}
            Ok(_) => return Err(io::Error::other(format!("{} is not a folder", at.display()))),
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                std::fs::create_dir(&at)?;
                made.push(at.clone());
            }
            Err(e) => return Err(e),
        }
    }
    Ok(())
}

/// Copies `from` to `to` through a part file beside it: the part is written, synced and read back (it must have the same
/// bytes), and only then renamed over `to`. Until that rename a file at `to` stays exactly as it was, whatever fails
/// (a full card, a refused write, a stop). The rename's folder is synced by the caller.
fn copy_checked(from: &Path, to: &Path) -> io::Result<u64> {
    let part = to.with_extension(match to.extension() {
        Some(e) => format!("{}.media-part", e.to_string_lossy()),
        None => "media-part".into(),
    });
    // A part left by a move that was cut off is ours (never listed, never moved); anything else there is in the way.
    match std::fs::symlink_metadata(&part) {
        Ok(m) if m.file_type().is_file() => std::fs::remove_file(&part)?,
        Ok(_) => return Err(io::Error::other(format!("{} is in the way", part.display()))),
        Err(_) => {}
    }
    let result = (|| {
        let mut src = std::fs::File::open(from)?;
        let mut dst = std::fs::OpenOptions::new().write(true).create_new(true).open(&part)?;
        let mut sum = crc32fast::Hasher::new();
        let mut buf = vec![0u8; 256 << 10];
        let mut len = 0u64;
        loop {
            let n = src.read(&mut buf)?;
            if n == 0 {
                break;
            }
            sum.update(&buf[..n]);
            dst.write_all(&buf[..n])?;
            len += n as u64;
        }
        dst.sync_all()?;
        drop(dst);
        let mut back = crc32fast::Hasher::new();
        let mut f = std::fs::File::open(&part)?;
        let mut read = 0u64;
        loop {
            let n = f.read(&mut buf)?;
            if n == 0 {
                break;
            }
            back.update(&buf[..n]);
            read += n as u64;
        }
        if read != len || back.finalize() != sum.finalize() {
            return Err(io::Error::other(format!("the copy of {} differs", from.display())));
        }
        copy_fail_point()?;
        std::fs::rename(&part, to)?;
        Ok(len)
    })();
    if result.is_err() {
        let _ = std::fs::remove_file(&part);
    }
    result
}

#[cfg(test)]
thread_local! {
    /// Tests: how many copies succeed before one is refused (as a full or failing card refuses it).
    static FAIL_COPY_AFTER: std::cell::Cell<usize> = const { std::cell::Cell::new(usize::MAX) };
}

#[cfg(test)]
fn fail_copy_after(n: usize) {
    FAIL_COPY_AFTER.set(n);
}

fn copy_fail_point() -> io::Result<()> {
    #[cfg(test)]
    {
        let n = FAIL_COPY_AFTER.get();
        if n == 0 {
            return Err(io::Error::other("the card refused the write"));
        }
        FAIL_COPY_AFTER.set(n.saturating_sub(1));
    }
    Ok(())
}

/// The same bytes in both files.
fn same_file(a: &Path, b: &Path) -> bool {
    let (Ok(ma), Ok(mb)) = (std::fs::symlink_metadata(a), std::fs::symlink_metadata(b)) else { return false };
    if !(ma.is_file() && mb.is_file() && ma.len() == mb.len()) {
        return false;
    }
    let crc = |p: &Path| -> Option<u32> {
        let mut f = std::fs::File::open(p).ok()?;
        let mut h = crc32fast::Hasher::new();
        let mut buf = vec![0u8; 256 << 10];
        loop {
            let n = f.read(&mut buf).ok()?;
            if n == 0 {
                return Some(h.finalize());
            }
            h.update(&buf[..n]);
        }
    };
    crc(a).is_some_and(|x| crc(b) == Some(x))
}

/// A logo the player put there (`media::system_spine`): there is no other copy of it to fetch.
fn players_own(rel: &Path) -> bool {
    use crate::media::system_spine as spine;
    rel.starts_with(spine::FOLDER) && !rel.starts_with(Path::new(spine::FOLDER).join(spine::CACHE))
}

/// Copies the artwork of the place `from` into the place `to` (each the folder the artwork folders are in: a data folder
/// or a card's [`CARD_FOLDER`]), checking every copy. `progress` gets (bytes done, bytes in all); `stop` is asked between
/// files. On success every copy and every folder it is in are synced: nothing is removed yet, switch the place, then
/// [`remove_moved`]. On failure only the files and folders this move made are taken away again; an older copy this
/// move replaced holds the new picture's checked bytes (the one in use stays in `from`). Where both places have a logo of
/// the player's own under one name, neither is touched: each stays where it is, and the one in `to` shows after the switch.
pub fn move_media(from: &Path, to: &Path, progress: &dyn Fn(u64, u64), stop: &dyn Fn() -> bool) -> Result<Moved, MoveError> {
    let (a, b) = (resolved(from), resolved(to));
    if a.starts_with(&b) || b.starts_with(&a) {
        return Err(MoveError::Unsafe);
    }
    if std::fs::symlink_metadata(to).is_ok_and(|m| !m.file_type().is_dir()) {
        return Err(MoveError::Unsafe);
    }
    let mut made: Vec<PathBuf> = Vec::new();
    if let Some(parent) = to.parent() {
        if !real_dir(parent) {
            return Err(MoveError::Failed(format!("{} is not there", parent.display())));
        }
    }
    if !to.exists() {
        std::fs::create_dir(to).map_err(|e| MoveError::Failed(e.to_string()))?;
        made.push(to.to_path_buf());
    }
    let (files, total) = match inventory(from) {
        Ok(found) => found,
        Err(e) => {
            undo(&[], &made);
            return Err(MoveError::Failed(format!("{}: {e}", from.display())));
        }
    };
    let free = free_on(to);
    let need = total + RESERVE;
    if free < need {
        undo(&[], &made);
        return Err(MoveError::NoRoom { need, free });
    }
    let mut created: Vec<PathBuf> = Vec::new();
    let mut done = 0u64;
    progress(0, total);
    let mut moved = Moved::default();
    // Every folder a copy is in, up to `to`, and the one `to` is in: their entries must be on the disk before an
    // original goes.
    let mut folders_used: std::collections::BTreeSet<PathBuf> = std::collections::BTreeSet::new();
    if let Some(parent) = to.parent() {
        folders_used.insert(parent.to_path_buf());
    }
    for (rel, len) in files {
        if stop() {
            undo(&created, &made);
            return Err(MoveError::Stopped);
        }
        let (src, dst) = (from.join(&rel), to.join(&rel));
        let step = (|| -> io::Result<bool> {
            make_dirs(to, dst.parent().unwrap_or(to), &mut made)?;
            let mut at = dst.parent();
            while let Some(d) = at.filter(|d| d.starts_with(to)) {
                folders_used.insert(d.to_path_buf());
                at = d.parent();
            }
            let replaces = match std::fs::symlink_metadata(&dst) {
                // Already there with the same bytes (a move that was cut short before): kept, not made by this one,
                // and synced now, as the original goes after the switch.
                Ok(m) if m.is_file() && same_file(&src, &dst) => return std::fs::File::open(&dst)?.sync_all().map(|()| true),
                Ok(m) if m.is_file() && players_own(&rel) => {
                    println!("artwork: another {} is there already, both stay where they are", rel.display());
                    return Ok(false);
                }
                // An older copy of the same picture in pocket-ui's own folder: the one in use replaces it, by a rename
                // over it once the new copy is whole, so a failure keeps the older one.
                Ok(m) if m.is_file() => true,
                Ok(_) => return Err(io::Error::other(format!("{} is in the way", dst.display()))),
                Err(e) if e.kind() == io::ErrorKind::NotFound => false,
                Err(e) => return Err(e),
            };
            copy_checked(&src, &dst)?;
            if !replaces {
                created.push(dst.clone());
            }
            Ok(true)
        })();
        done += len;
        match step {
            // Only what is whole at the new place may go from the old one (`remove_moved`).
            Ok(true) => {
                moved.bytes += len;
                moved.files.push(rel);
            }
            Ok(false) => {}
            Err(e) => {
                undo(&created, &made);
                return Err(MoveError::Failed(e.to_string()));
            }
        }
        progress(done, total);
    }
    // Deepest first: a folder's own entry is in the one above it.
    let mut by_depth: Vec<PathBuf> = folders_used.into_iter().collect();
    by_depth.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
    for d in &by_depth {
        if let Err(e) = crate::fsutil::sync_dir_checked(d) {
            undo(&created, &made);
            return Err(MoveError::Failed(format!("{}: {e}", d.display())));
        }
    }
    Ok(moved)
}

/// Takes away what a failed move made: its copies, then its folders while empty.
fn undo(created: &[PathBuf], made: &[PathBuf]) {
    for f in created {
        let _ = std::fs::remove_file(f);
    }
    for d in made.iter().rev() {
        let _ = std::fs::remove_dir(d);
    }
}

/// After the switch: removes from `from` the files a move copied, each only while it is still a regular file and its copy
/// in `to` has the same bytes, then the folders left empty. Returns the bytes freed.
pub fn remove_moved(from: &Path, to: &Path, moved: &Moved) -> u64 {
    let mut freed = 0;
    let mut dirs: Vec<PathBuf> = Vec::new();
    for rel in &moved.files {
        if rel.components().any(|c| !matches!(c, Component::Normal(_))) {
            continue;
        }
        let (src, dst) = (from.join(rel), to.join(rel));
        let Ok(m) = std::fs::symlink_metadata(&src) else { continue };
        if !m.file_type().is_file() || !same_file(&src, &dst) {
            continue;
        }
        if std::fs::remove_file(&src).is_ok() {
            freed += m.len();
        }
        let mut at = rel.parent();
        while let Some(p) = at.filter(|p| !p.as_os_str().is_empty()) {
            dirs.push(from.join(p));
            at = p.parent();
        }
    }
    dirs.sort_by_key(|d| std::cmp::Reverse(d.components().count()));
    dirs.dedup();
    for d in dirs {
        if real_dir(&d) {
            let _ = std::fs::remove_dir(&d);
        }
    }
    freed
}

/// Gets a card's folder ready: the folder, and the note that keeps its pictures out of Android's gallery.
pub fn prepare_card(card: &Path) -> io::Result<PathBuf> {
    if !real_dir(card) {
        return Err(io::Error::other("the card is not there"));
    }
    let media = card.join(CARD_FOLDER);
    match std::fs::symlink_metadata(&media) {
        Ok(m) if m.file_type().is_dir() => {}
        Ok(_) => return Err(io::Error::other(format!("{} is not a folder", media.display()))),
        Err(_) => std::fs::create_dir(&media)?,
    }
    let note = media.join(NO_MEDIA);
    if std::fs::symlink_metadata(&note).is_err() {
        std::fs::write(&note, b"")?;
    }
    Ok(media)
}

/// After moving back from a card: its folder goes when nothing but the gallery note is left in it.
pub fn tidy_card(media: &Path) {
    let only_note = std::fs::read_dir(media).map(|d| d.flatten().all(|e| e.file_name() == NO_MEDIA)).unwrap_or(false);
    if only_note && real_dir(media) {
        let _ = std::fs::remove_file(media.join(NO_MEDIA));
        let _ = std::fs::remove_dir(media);
    }
}

#[cfg(test)]
#[path = "media_place_tests.rs"]
mod tests;
