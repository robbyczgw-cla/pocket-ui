//! The removable cards and drives on an Android device: which folders under `/storage` are one, and which ones Android
//! itself reports.
//!
//! * **Two sources.** Listing `/storage` finds a card by its name (`1234-ABCD`, a longer hex id). Many phones and handhelds
//!   with Android 11 or newer refuse that listing, All files access or not, though the card's own folder reads fine;
//!   others mount a card under a label ("SDCARD1") or outside `/storage`. So Android is asked as well
//!   (`PocketBase.removableVolumes`, its `StorageManager`), and both answers become one list ([`roots`]). Artwork storage,
//!   the games folders, the first start and the save mirror all use it.
//! * **Safe paths.** A folder counts only when it is a real folder, no link on the way there, and never internal storage
//!   ([`safe_root`], [`usable`]). A name from the listing alone still has to look like a card's id; only a volume Android
//!   reports may have any plain name.
//! * **ROCKNIX's partition** of a dual-boot handheld is left out ([`is_rocknix_storage`]), whoever names it.

use std::path::{Path, PathBuf};
use std::sync::RwLock;

/// Tests and the Linux build in Android's profile: the removable volumes Android would report, one path per line.
pub const VOLUMES_ENV: &str = "POCKETUI_ANDROID_VOLUMES";

/// Android's own folders under `/storage`: internal storage and the link to it.
const INTERNAL: &[&str] = &["emulated", "self"];
/// Where no card is ever mounted (`/sdcard` is a link to internal storage).
const NO_CARD_BELOW: &[&str] = &["acct", "apex", "bin", "config", "data", "data_mirror", "dev", "etc", "metadata", "odm", "oem", "proc", "product", "sdcard", "sys", "system", "system_ext", "vendor"];

/// Every root Android reported since the start, a card taken out meanwhile too: what [`split`] and [`root_named`] know.
static KNOWN: RwLock<Vec<PathBuf>> = RwLock::new(Vec::new());
/// Android's last answer, for a call that fails: a card must not vanish from the shelf because one question did.
#[cfg(target_os = "android")]
static LAST: RwLock<String> = RwLock::new(String::new());

/// The child of `dir` named `name` in any case, with its real name ("Roms", "GBA"); None when there is none.
pub fn child_ci(dir: &Path, name: &str) -> Option<PathBuf> {
    let exact = dir.join(name);
    std::fs::read_dir(dir)
        .ok()?
        .filter_map(|e| e.ok())
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .map(|e| e.path())
        .find(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case(name)))
        .or_else(|| exact.is_dir().then_some(exact))
}

/// Whether a volume under /storage is a card (`1234-ABCD`: FAT and exFAT cards). A long UUID is a Linux partition another
/// system on the handheld owns (ROCKNIX's games beside Android on an Odin or Retroid): its games are that system's, often
/// copies of the ones here, and are left to it.
pub fn is_card(volume: &str) -> bool {
    let b = volume.as_bytes();
    b.len() == 9 && b[4] == b'-' && b.iter().enumerate().all(|(i, c)| i == 4 || c.is_ascii_hexdigit())
}

/// A card or drive under /storage with a longer id than `is_card`'s: an ext4 card's UUID (dashes), an NTFS card's 16-digit
/// serial. AYN's and Retroid's Android show a card that isn't FAT by such a name (Odin 2 Portal, Thor).
pub fn is_long_volume(volume: &str) -> bool {
    !is_card(volume)
        && (8..=36).contains(&volume.len())
        && volume.bytes().all(|c| c.is_ascii_hexdigit() || c == b'-')
        && volume.bytes().filter(u8::is_ascii_hexdigit).count() >= 8
}

/// A ROCKNIX card's games partition: ROCKNIX's /storage has `.config` with its `system` settings, and `.update` for its
/// updates. Its games are ROCKNIX's on a dual-boot handheld, often copies of the ones here, and are left to it (the first
/// start offers them). A `.config` alone (other apps make one) is no ROCKNIX card.
pub fn is_rocknix_storage(volume: &Path) -> bool {
    child_ci(volume, ".config").is_some_and(|c| child_ci(&c, "system").is_some()) || (child_ci(volume, ".config").is_some() && child_ci(volume, ".update").is_some())
}

/// One plain folder name a card may have ("1234-ABCD", "SDCARD1", "Samsung Card"): never a path, a hidden folder or
/// Android's internal storage.
pub fn name_ok(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('.')
        && name.trim() == name
        && !name.contains(['/', '\\'])
        && !name.chars().any(char::is_control)
        && !INTERNAL.iter().any(|i| name.eq_ignore_ascii_case(i))
}

/// `path` as a card's root: absolute, written plainly (no `..`, `.`, doubled or trailing `/`, control characters), its last
/// part a [`name_ok`] name, not on internal storage and not a place no card is mounted.
pub fn safe_root(path: &str) -> Option<PathBuf> {
    let parts: Vec<&str> = path.strip_prefix('/')?.split('/').collect();
    let plain = parts.last().is_some_and(|p| name_ok(p))
        && parts.iter().all(|p| !matches!(*p, "" | "." | "..") && !p.chars().any(char::is_control) && !INTERNAL.iter().any(|i| p.eq_ignore_ascii_case(i)));
    let mount_folder = matches!(parts[..], ["storage" | "mnt"] | ["mnt", "media_rw"]);
    (plain && !mount_folder && !NO_CARD_BELOW.contains(&parts[0]) && parts[..] != ["mnt", "sdcard"]).then(|| PathBuf::from(path))
}

/// `root` is there now: a real folder, and no folder on the way to it is a link. A parent that can't be looked at (Android
/// hides some) is no reason against it.
pub fn usable(root: &Path) -> bool {
    std::fs::symlink_metadata(root).is_ok_and(|m| m.file_type().is_dir())
        && root.ancestors().skip(1).all(|a| std::fs::symlink_metadata(a).map_or(true, |m| !m.file_type().is_symlink()))
}

/// The safe roots in an answer of `removableVolumes` (one path per line), each once.
pub fn parse(answer: &str) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
    for root in answer.split('\n').filter_map(safe_root) {
        if !out.contains(&root) {
            out.push(root);
        }
    }
    out
}

/// The removable volumes Android reports as mounted, those that are [`usable`] now.
pub fn reported() -> Vec<PathBuf> {
    #[cfg(target_os = "android")]
    let answer = match crate::platform::android::strings("removableVolumes", &[]) {
        Ok(answer) => {
            LAST.write().unwrap_or_else(|p| p.into_inner()).clone_from(&answer);
            answer
        }
        Err(_) => LAST.read().unwrap_or_else(|p| p.into_inner()).clone(),
    };
    #[cfg(not(target_os = "android"))]
    let answer = std::env::var(VOLUMES_ENV).unwrap_or_default();
    let mut roots = parse(&answer);
    roots.retain(|r| usable(r));
    remember(&roots);
    roots
}

fn remember(roots: &[PathBuf]) {
    if roots.iter().all(|r| KNOWN.read().unwrap_or_else(|p| p.into_inner()).contains(r)) {
        return;
    }
    let mut known = KNOWN.write().unwrap_or_else(|p| p.into_inner());
    for r in roots {
        if !known.contains(r) {
            known.push(r.clone());
        }
    }
}

/// The names of the cards the listing of `storage` shows ([`is_card`], [`is_long_volume`]).
pub fn listed_name(name: &str) -> bool {
    is_card(name) || is_long_volume(name)
}

/// Whether the player's games and files on the volume at `root` are Android's to use: every volume but a ROCKNIX card's
/// partition. A FAT card (`1234-ABCD`) always is.
fn ours(root: &Path) -> bool {
    root.file_name().and_then(|n| n.to_str()).is_some_and(is_card) || !is_rocknix_storage(root)
}

/// Every card and drive to use, in name order: those `storage` (`/storage`) lists by a card's id and those Android
/// `reported`, each once. One card seen under two mounts has the same folder name in both; the one under `storage` counts.
pub fn merged(storage: &Path, reported: &[PathBuf]) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(storage)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_name().to_str().is_some_and(listed_name))
        .map(|e| e.path())
        .collect();
    let (inside, outside): (Vec<&PathBuf>, Vec<&PathBuf>) = reported.iter().partition(|r| r.parent() == Some(storage));
    for r in inside.into_iter().chain(outside) {
        if r.to_str().and_then(safe_root).is_some() && !out.iter().any(|o| o.file_name() == r.file_name()) {
            out.push(r.clone());
        }
    }
    out.retain(|r| usable(r) && ours(r));
    out.sort();
    out
}

/// [`merged`] with what Android reports now.
pub fn roots(storage: &Path) -> Vec<PathBuf> {
    merged(storage, &reported())
}

/// How a setting names the volume at `root`: its folder name under `storage`, or its whole path when it is mounted
/// elsewhere. `storage.join(id)` is the root again either way.
pub fn id(storage: &Path, root: &Path) -> Option<String> {
    let id = if root.parent() == Some(storage) { root.file_name()?.to_str()? } else { root.to_str()? };
    id_ok(id).then(|| id.to_string())
}

/// A saved [`id`] that may be used: one plain name, or a card's whole path.
pub fn id_ok(id: &str) -> bool {
    name_ok(id) || safe_root(id).is_some()
}

/// The volume's name and the path inside it of a file on a volume Android reported ("SDCARD1", "ROMs/gba/x.gba").
pub fn split(path: &Path) -> Option<(String, String)> {
    let known = KNOWN.read().unwrap_or_else(|p| p.into_inner());
    let root = known.iter().filter(|r| path.starts_with(r)).max_by_key(|r| r.as_os_str().len())?;
    Some((root.file_name()?.to_str()?.to_string(), path.strip_prefix(root).ok()?.to_str()?.to_string()))
}

/// The root of the volume Android reported by that folder name.
pub fn root_named(name: &str) -> Option<PathBuf> {
    KNOWN.read().unwrap_or_else(|p| p.into_inner()).iter().find(|r| r.file_name().is_some_and(|n| n == name)).cloned()
}

#[cfg(test)]
#[path = "android_volumes_tests.rs"]
mod tests;
