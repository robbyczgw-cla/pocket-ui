//! Settings → Backup & reset: the player's saves and save states copied to a dated folder and put back from one. Flashing
//! a card again is the only way back from a bad system update, and it erases what is on that card.
//!
//! What goes in is decided by one function, [`wanted`], for a backup and for a restore alike: battery saves and states
//! beside the games, `savestates/`, the standalone emulators' save folders as Sync knows them (`sync::Share`), the PSP
//! memory stick's `PSP/SAVEDATA`, Flycast's Dreamcast memory cards in `bios/dc`, and dArkOS's own saves folder
//! (`/storage/saves`). No game and no BIOS file. A folder holds `files/` and a `saves.json` listing every file's place and
//! time. That list has its own name and the folders their own place, so settings backups don't list them and Storage's
//! clean-up never deletes one.
//! A file name the backup's file system can't hold (a second card in exFAT) gets another name there, the list has the real one.
//!
//! A restore never overwrites what is newer: that file stays, and the backup's copy stays in the backup. What it does replace
//! is copied to a backup of its own first (`Reason::BeforeRestore`). A PSP save goes back as one folder ([`psp`]). Every call
//! reads and writes files: run them on a thread.
//!
//! Up to 0.9 a game and the patch beside it had the same files, and a backup of those times doesn't say whose they are. They
//! stay in it until the player says so ([`Unsorted`]).

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
#[cfg(not(feature = "brick"))]
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use crate::backup::Reason;
use crate::fsutil::Swapped;
use crate::moments::outside;
use crate::softpatch::{self, Group};

/// Where the folders go: beside the settings backups, on the games part of the card. A second card holds it, if there is one.
pub const ROOT: &str = "/storage/roms/backup/pocket-ui-saves";
/// The list in every folder. Not `backup::MANIFEST`: an older pocket-ui must not take this for a backup of its settings.
pub const MANIFEST: &str = "saves.json";
/// Paths in a backup are relative to this.
pub const STORAGE: &str = "/storage";
const FILES: &str = "files";
const MAKING: &str = ".making-saves-";
/// File times closer than this are the same time: FAT family file systems and copies through a computer round them.
const SAME_TIME: u64 = 2;
/// Beyond the files themselves.
const SPARE: u64 = 16 << 20;
/// Written to the card this often, so the count on the page follows the card and not its cache, which a slow card would
/// otherwise empty for minutes at the end, with the page at the last file.
const FLUSH_EVERY: u64 = 32 << 20;
/// Top folders of the games part that are not walked: backups of backups, and the versions Sync set aside.
const NEVER: &[&str] = &["backup", "backups", "sync-backups"];

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Item {
    /// Relative to `/storage`: `roms/gba/Game.srm`.
    pub path: String,
    /// Relative to the backup's folder.
    pub stored: String,
    pub bytes: u64,
    /// Unix time in seconds.
    pub modified: u64,
    /// SHA-256 of the bytes copied into the backup (hex), taken during the copy. It decides whether the save on the card is
    /// the same and whether the copy a restore stages is what was backed up: a change that keeps the size (a save written
    /// again, a backup file edited over the file share) shows only in the bytes. Lists of older versions have none; there the
    /// size and time decide, as they always did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sha256: Option<String>,
}

#[derive(Clone, Debug, PartialEq, serde::Serialize, serde::Deserialize)]
pub struct Manifest {
    pub version: u32,
    pub created: u64,
    pub reason: Reason,
    pub app: String,
    pub items: Vec<Item>,
    /// What could not be read when it was made, by place.
    #[serde(default)]
    pub unreadable: Vec<String>,
    /// The groups ([`Unsorted::id`]) that a game and the patch beside it still shared when this was made. Every other file
    /// under a game's own name is the original's. None: made by a version that didn't know, so nothing here says it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub unsorted: Option<Vec<String>>,
}

/// A saves backup on the card.
#[derive(Clone, Debug, PartialEq)]
pub struct SavesBackup {
    pub dir: PathBuf,
    pub manifest: Manifest,
}

impl SavesBackup {
    pub fn bytes(&self) -> u64 {
        self.manifest.items.iter().map(|i| i.bytes).sum()
    }
}

/// What a job has done, for the page to read while it paints; `cancel` stops it between two files.
#[derive(Debug, Default)]
pub struct Progress {
    pub done: AtomicUsize,
    pub total: AtomicUsize,
    pub cancel: AtomicBool,
}

/// `pattern` of a `.stignore` line, from the start of `path`: Syncthing's `*` stays within a folder, and a folder that matches
/// holds what is in it.
fn line_matches(pattern: &str, path: &str) -> bool {
    fn glob(p: &str, s: &str) -> bool {
        match p.split_once('*') {
            None => p == s,
            Some((a, b)) => s.len() >= a.len() + b.len() && s.starts_with(a) && s.ends_with(b),
        }
    }
    let mut parts = path.split('/');
    pattern.trim_start_matches('/').split('/').all(|p| parts.next().is_some_and(|s| glob(p, s)))
}

/// A `Dir`'s `.stignore` asked for one file below it: does it share it?
fn shared(ignore: &[&str], sub: &str) -> bool {
    for line in ignore {
        let (keep, pattern) = match line.strip_prefix('!') {
            Some(p) => (true, p),
            None => (false, *line),
        };
        if pattern == "*" || line_matches(pattern, sub) {
            return keep;
        }
    }
    true
}

/// Whether `name` is a save's or a state's. So is a copy beside a save, which another one took the place of
/// (`fsutil::SaveConflict`): it is the only one of what was played then.
fn is_save_name(name: &str) -> bool {
    let name = crate::fsutil::conflict_of(name).unwrap_or(name);
    let lower = name.to_ascii_lowercase();
    // One that is on its way (`fsutil::settle_save`).
    if lower.starts_with('.') && lower.contains(".save-") {
        return false;
    }
    lower.contains(".pstate") || crate::sync::save_extensions().any(|e| lower.ends_with(&format!(".{e}")))
}

/// Whether `rel` is a save an emulator keeps in a folder of its own, wherever its games are: PS2 cards, Dolphin, Azahar, ScummVM.
fn in_emulator_folder(rel: &str) -> bool {
    use crate::sync::Share;
    for dir in [Share::Ps2Cards, Share::Dolphin, Share::Azahar].iter().flat_map(|s| s.dirs()) {
        let base = dir.path.trim_start_matches(STORAGE).trim_start_matches('/');
        let Some(sub) = rel.strip_prefix(base).and_then(|s| s.strip_prefix('/')) else { continue };
        if shared(dir.ignore, sub) {
            return true;
        }
    }
    // ScummVM's saves have many endings (`monkey.s01`) and nothing else lives in that folder.
    if rel.strip_prefix(scummvm_saves()).is_some_and(|sub| sub.starts_with('/') && sub.len() > 1) {
        return true;
    }
    false
}

/// A save that belongs to a game by its place: beside the game (`roms/<system>/`) or in the saves folder of a device that
/// keeps them apart (`saves/<system>/`). `web::migration_bundle` puts it where the other device looks for it.
#[derive(Debug, PartialEq)]
pub struct GameSave<'a> {
    /// In the saves folder, not beside the game.
    pub own: bool,
    pub system: &'a str,
    /// The folders between the system's and the save (`RPG/Japan`), or none.
    pub folders: &'a str,
    /// A PSP save's slot folder (`ULUS10041`), which is one save with everything in it.
    pub psp_slot: Option<&'a str>,
    /// The file, in its slot folder for a PSP save.
    pub file: &'a str,
}

/// Which game's save `rel` ([`wanted`], relative to `/storage`) is by its place. None: it has a fixed place on every device
/// (an emulator's own folder, the Dreamcast cards in `bios/dc`, the states), or no system.
pub fn game_save(rel: &str) -> Option<GameSave<'_>> {
    let (base, rest) = rel.split_once('/')?;
    if (base != "roms" && base != OWN_SAVES) || !wanted(rel) || in_emulator_folder(rel) {
        return None;
    }
    let (system, below) = rest.split_once('/')?;
    if system == "savestates" || system.eq_ignore_ascii_case("bios") {
        return None;
    }
    let own = base == OWN_SAVES;
    if let Some(n) = psp_slot_parts(rest) {
        let parts: Vec<&str> = rest.splitn(n + 1, '/').collect();
        // `psp / folders / PSP / SAVEDATA / slot / file`
        let folders: usize = parts[1..n - 3].iter().map(|p| p.len() + 1).sum();
        return Some(GameSave { own, system, folders: &below[..folders.saturating_sub(1)], psp_slot: Some(parts[n - 1]), file: parts[n] });
    }
    let (folders, file) = below.rsplit_once('/').unwrap_or(("", below));
    Some(GameSave { own, system, folders, psp_slot: None, file })
}

/// Whether a backup holds, and a restore writes, this path relative to `/storage`. A list edited over the file share can't
/// reach anything else.
pub fn wanted(rel: &str) -> bool {
    let plain = !rel.is_empty() && !rel.contains('\\') && Path::new(rel).components().all(|c| matches!(c, std::path::Component::Normal(_)));
    if !plain || outside::is_private(Path::new(rel)) || is_psp_system(rel) {
        return false;
    }
    if in_emulator_folder(rel) {
        return true;
    }
    // dArkOS's own saves folder (`POCKET_CORE_SAVE_DIR=/storage/saves`, deploy/darkos/start.sh): `<system>/<game>.srm`, and
    // its `psp` the PPSSPP memory stick. Its `backup` holds the older saves (`save_history`), never taken as active ones.
    if let Some(rest) = rel.strip_prefix(OWN_SAVES).and_then(|s| s.strip_prefix('/')) {
        let (top, _) = rest.split_once('/').unwrap_or(("", rest));
        if top.is_empty() || NEVER.iter().any(|n| n.eq_ignore_ascii_case(top)) || top.starts_with('.') {
            return false;
        }
        return is_save_below(rest);
    }
    let Some(rest) = rel.strip_prefix("roms/") else { return false };
    let (top, below) = rest.split_once('/').unwrap_or(("", rest));
    if top == "savestates" {
        return true;
    }
    // Dreamcast: Flycast's and Nodosumi's memory cards lie in `bios/dc`, and only they count there.
    if top.eq_ignore_ascii_case("bios") {
        return below.split_once('/').is_some_and(|(dir, rest)| dir.eq_ignore_ascii_case("dc") && (is_flycast_vmu(rest) || is_nodosumi_vmu(rest)));
    }
    // Beside the games. BIOS files and the 3DS's installed games have their own rule above, and nothing else of them counts.
    if NEVER.iter().any(|n| n.eq_ignore_ascii_case(top))
        || top.starts_with('.')
        || rest.starts_with("3ds/azahar/")
    {
        return false;
    }
    is_save_below(rest)
}

/// dArkOS's saves folder relative to `/storage` (`POCKET_CORE_SAVE_DIR`). Nothing lives there on ROCKNIX.
const OWN_SAVES: &str = "saves";

/// Whether the file `rest` (below `roms/` or dArkOS's `saves/`) is a save or state by its name. In a PSP save's folder
/// (`psp/PSP/SAVEDATA/<game>/<file>`, or the same below any folder of games: dArkOS's `psp/ppsspp`, the saves beside games in
/// folders of their own at any depth, `hostsys::psp_memory_stick`; an archived copy is taken too: losing a save is worse than
/// copying one twice) only [`is_allowed_psp_save_filename`] decides; nothing else of the stick (the games, PPSSPP's
/// settings) counts.
fn is_save_below(rest: &str) -> bool {
    let name = rest.rsplit('/').next().unwrap_or("");
    if psp_slot_parts(rest).is_some() {
        return is_allowed_psp_save_filename(name);
    }
    is_save_name(name)
}

/// Endings no PSP game writes as save data. A list of what is refused, never of what is taken: a game names its files as it
/// likes (`00000000.000` in Metal Gear Solid: Peace Walker, `GAMEDATA` without an ending in inviZimals), and a name missing
/// from a list of known saves would leave the backup without a word.
const NOT_PSP_SAVE: &[&str] = &[
    // Archives and game images.
    "zip", "7z", "rar", "tar", "gz", "tgz", "xz", "bz2", "zst", "iso", "cso", "zso", "chd", "pbp",
    // Logs, temporary files and copies.
    "log", "tmp", "temp", "bak", "part", "partial", "lock", "lck",
    // Keys and certificates.
    "p12", "pfx", "p8", "pem", "key", "crt", "cer", "csr", "jks", "keystore", "ppk", "kdbx", "ovpn",
    // Texts and settings of other programs.
    "json", "txt", "conf", "yaml", "yml", "toml",
    // Scripts and programs.
    "sh", "bash", "bat", "cmd", "ps1", "py", "exe", "so", "dll", "apk",
];

/// Whole names without a telling ending that are no save either.
const NOT_PSP_SAVE_NAMES: &[&str] =
    &["id_rsa", "id_dsa", "id_ecdsa", "id_ed25519", "authorized_keys", "known_hosts", "passwd", "shadow", "thumbs.db", "desktop.ini"];

/// Whether `part`, one of the parts after a dot in a file name, marks a save state: `ppst`, `pstate1`, `state3`.
fn is_state_part(part: &str) -> bool {
    part.starts_with("pstate")
        || matches!(part, "ppst" | "sstate" | "savestate")
        || part.strip_prefix("state").is_some_and(|n| n.bytes().all(|b| b.is_ascii_digit()))
}

/// Whether a file of this name in a PSP save's folder (`SAVEDATA/<game>/`) belongs to the save. All of them do but hidden
/// files, save states and what [`NOT_PSP_SAVE`] and [`NOT_PSP_SAVE_NAMES`] name.
pub fn is_allowed_psp_save_filename(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    if lower.is_empty() || lower.starts_with('.') || lower.ends_with('~') || NOT_PSP_SAVE_NAMES.contains(&lower.as_str()) {
        return false;
    }
    let mut parts = lower.split('.').skip(1).peekable();
    while let Some(part) = parts.next() {
        if is_state_part(part) || (parts.peek().is_none() && NOT_PSP_SAVE.contains(&part)) {
            return false;
        }
    }
    true
}

/// How many parts of `rest` name the PSP save's slot folder (`psp/PSP/SAVEDATA/<game>`: 4), if it is a file of one.
fn psp_slot_parts(rest: &str) -> Option<usize> {
    let parts: Vec<&str> = rest.split('/').collect();
    if !parts.first().is_some_and(|t| t.eq_ignore_ascii_case("psp")) {
        return None;
    }
    (1..parts.len()).find_map(|i| {
        let stick = parts.get(i).is_some_and(|p| p.eq_ignore_ascii_case("PSP")) && parts.get(i + 1).is_some_and(|p| p.eq_ignore_ascii_case("SAVEDATA"));
        (stick && parts.len() >= i + 4).then_some(i + 3)
    })
}

/// Whether `rel` is, or lies in, the part of a PSP memory stick that holds no saves: `PSP/NAND` (fonts PPSSPP installed from a
/// disc), `PSP/PLUGINS`, `PSP/TEXTURES`, below `roms/psp/` or `saves/psp/` and any folders of games. The first `PSP` with one of
/// the stick's folders right below decides, so a folder of games that is called `NAND` itself loses nothing.
fn is_psp_system(rel: &str) -> bool {
    let mut parts = rel.split('/');
    if !parts.next().is_some_and(|base| base == "roms" || base == OWN_SAVES) || !parts.next().is_some_and(|s| s.eq_ignore_ascii_case("psp")) {
        return false;
    }
    let below: Vec<&str> = parts.collect();
    let is = |name: &str, one: &str| name.eq_ignore_ascii_case(one);
    below
        .windows(2)
        .filter(|w| is(w[0], "PSP"))
        .find_map(|w| if is(w[1], "SAVEDATA") { Some(false) } else { ["NAND", "PLUGINS", "TEXTURES"].iter().any(|n| is(w[1], n)).then_some(true) })
        .unwrap_or(false)
}

/// The slot folder of a PSP save file relative to `/storage` (`roms/psp/PSP/SAVEDATA/ULUS10041`), which a restore puts back
/// as one: a game reads `DATA.BIN` and `PARAM.SFO` together.
fn psp_slot(rel: &str) -> Option<&str> {
    let (base, rest) = rel.split_once('/')?;
    if base != "roms" && base != OWN_SAVES {
        return None;
    }
    let n = psp_slot_parts(rest)?;
    let end = rest.split('/').take(n).map(str::len).sum::<usize>() + n - 1;
    Some(&rel[..base.len() + 1 + end])
}

/// A Dreamcast memory card as Flycast names it: `<game id>_vmu_save_A1.bin` (one per game) or `vmu_save_A1.bin`.
fn is_flycast_vmu(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    let Some(stem) = lower.strip_suffix(".bin") else { return false };
    let Some((before, slot)) = stem.rsplit_once("vmu_save_") else { return false };
    let b = slot.as_bytes();
    b.len() == 2 && (b'a'..=b'd').contains(&b[0]) && (b'1'..=b'2').contains(&b[1]) && (before.is_empty() || before.ends_with('_'))
}

/// A Dreamcast memory card as Nodosumi names it under `bios/dc`:
/// `vmu/<game>/vmu0.bin`..`vmu3.bin` (per-game) or `vmu0.bin`..`vmu3.bin` (shared).
/// Rejects BIOS/flash files, config, shader caches, and backups.
fn is_nodosumi_vmu(rest: &str) -> bool {
    fn is_slot(name: &str) -> bool {
        let lower = name.to_ascii_lowercase();
        let Some(slot) = lower.strip_prefix("vmu").and_then(|s| s.strip_suffix(".bin")) else { return false };
        slot.len() == 1 && (b'0'..=b'3').contains(&slot.as_bytes()[0])
    }
    let parts: Vec<&str> = rest.split('/').collect();
    match parts.as_slice() {
        [file] => is_slot(file),
        [dir, game, file] => dir.eq_ignore_ascii_case("vmu") && !game.is_empty() && is_slot(file),
        _ => false,
    }
}

/// ScummVM's save folder relative to `/storage`, outside the games.
fn scummvm_saves() -> &'static str {
    crate::hostsys::SCUMMVM_SAVES.trim_start_matches(STORAGE).trim_start_matches('/')
}

fn seconds(m: &std::fs::Metadata) -> u64 {
    m.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs())
}

/// Each file once, sorted: one reached by two ways (dArkOS shows the PSP memory stick read only in `roms/psp/ppsspp` and
/// writable in `saves/psp`, deploy/darkos/start.sh) is kept under the writable one, `saves/`, or else the first by name.
fn dedup(items: Vec<Item>, ids: Vec<(u64, u64)>) -> Vec<Item> {
    let mut pairs: Vec<(Item, (u64, u64))> = items.into_iter().zip(ids).collect();
    pairs.sort_by(|a, b| a.0.path.cmp(&b.0.path));
    let mut at: std::collections::HashMap<(u64, u64), usize> = std::collections::HashMap::new();
    let mut out: Vec<Option<Item>> = Vec::with_capacity(pairs.len());
    for (item, id) in pairs {
        match at.get(&id) {
            Some(&i) => {
                let first = out[i].as_ref().is_some_and(|f| f.path.starts_with("saves/"));
                if !first && item.path.starts_with("saves/") {
                    out[i] = None;
                    at.insert(id, out.len());
                    out.push(Some(item));
                }
            }
            None => {
                at.insert(id, out.len());
                out.push(Some(item));
            }
        }
    }
    let mut out: Vec<Item> = out.into_iter().flatten().collect();
    out.sort_by(|a, b| a.path.cmp(&b.path));
    out
}

/// All that `wanted` takes under `storage`, sorted, and how many entries could not be looked at or named. Names only, a
/// `stat` for what is taken: a card full of games costs its folder listings.
fn walk(storage: &Path) -> (Vec<Item>, usize) {
    let mut stack: Vec<String> = vec!["roms".into()];
    stack.extend(crate::sync::Share::Dolphin.dirs().iter().map(|d| d.path.trim_start_matches(STORAGE).trim_start_matches('/').to_string()).filter(|p| !p.starts_with("roms/")));
    stack.push(scummvm_saves().to_string());
    stack.push(OWN_SAVES.to_string());
    let (mut out, mut skipped) = (Vec::new(), 0);
    let mut ids: Vec<(u64, u64)> = Vec::new();
    while let Some(rel) = stack.pop() {
        let rd = match std::fs::read_dir(storage.join(&rel)) {
            Ok(rd) => rd,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => {
                skipped += 1;
                continue;
            }
        };
        for e in rd {
            let Ok(e) = e else {
                skipped += 1;
                continue;
            };
            let name = e.file_name();
            let Some(name) = name.to_str() else {
                skipped += 1;
                continue;
            };
            // A game's private files, and the mark that is only true for the file beside it: neither listed nor entered.
            if outside::stays_here(std::ffi::OsStr::new(name)) {
                continue;
            }
            let child = format!("{rel}/{name}");
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_dir() {
                if is_psp_system(&child) {
                    continue;
                }
                if (rel != "roms" && rel != OWN_SAVES) || !(NEVER.iter().any(|n| n.eq_ignore_ascii_case(name)) || name.starts_with('.')) {
                    stack.push(child);
                }
            } else if kind.is_file() && wanted(&child) {
                match e.metadata() {
                    Ok(m) => {
                        use std::os::unix::fs::MetadataExt;
                        ids.push((m.dev(), m.ino()));
                        out.push(Item { path: child, stored: String::new(), bytes: m.len(), modified: seconds(&m), sha256: None });
                    }
                    Err(_) => skipped += 1,
                }
            }
        }
    }
    (dedup(out, ids), skipped)
}

/// Every save and state a backup would take under `storage` (paths relative to it), sorted, and how many entries could not
/// be looked at: the web companion's "all saves as a ZIP" takes the same files.
pub fn on_card(storage: &Path) -> (Vec<Item>, usize) {
    walk(storage)
}

/// Free bytes and the size of a cluster on the file system that will hold `path`, the nearest folder that exists asked.
fn room(path: &Path) -> Option<(u64, u64)> {
    let there = path.ancestors().find(|p| p.exists())?;
    let (free, _) = crate::storage::free_space(there)?;
    let c = std::ffi::CString::new(std::os::unix::ffi::OsStrExt::as_bytes(there.as_os_str())).ok()?;
    // SAFETY: statvfs only writes into the struct we pass.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    (unsafe { libc::statvfs(c.as_ptr(), &mut st) } == 0).then_some((free, (st.f_bsize as u64).max(512)))
}

/// What the files take on a file system of this cluster size, with their folders' entries and a little spare.
fn needed(items: &[Item], cluster: u64) -> u64 {
    items.iter().map(|i| i.bytes.div_ceil(cluster) * cluster + cluster).sum::<u64>() + SPARE
}

/// The page's first step: what a backup would hold and whether it fits.
#[derive(Clone, Debug, PartialEq)]
pub struct Plan {
    pub items: Vec<Item>,
    pub bytes: u64,
    /// None: the file system didn't say.
    pub free: Option<u64>,
    pub needed: u64,
    pub skipped: usize,
    /// The games part is a second card: flashing the system card leaves the backup alone.
    pub second_card: bool,
}

impl Plan {
    pub fn fits(&self) -> bool {
        self.free.is_none_or(|f| f >= self.needed)
    }
}

/// A games card in the second slot, as the mount table says.
pub fn second_card() -> bool {
    let mounts = std::fs::read_to_string("/proc/mounts").unwrap_or_default();
    matches!(crate::games_card::card_of(&mounts, |p| p.exists()), crate::games_card::Card::In(_))
}

pub fn measure(storage: &Path, root: &Path, second_card: bool) -> Plan {
    let (items, skipped) = walk(storage);
    let bytes = items.iter().map(|i| i.bytes).sum();
    let (free, needed) = match room(root) {
        Some((free, cluster)) => (Some(free), needed(&items, cluster)),
        None => (None, 0),
    };
    Plan { items, bytes, free, needed, skipped, second_card }
}

/// The name of `rel` on any file system: what FAT and exFAT refuse becomes `_`, and two that differ only there or in case
/// get a number.
fn stored_name(rel: &str, used: &mut HashSet<String>) -> String {
    let clean = |part: &str| -> String {
        let s: String = part.chars().map(|c| if c.is_control() || "<>:\"|?*\\".contains(c) { '_' } else { c }).collect();
        let t = s.trim_end_matches(['.', ' ']);
        if t.is_empty() { "_".to_string() } else { t.to_string() }
    };
    let base = format!("{FILES}/{}", rel.split('/').map(clean).collect::<Vec<_>>().join("/"));
    let mut name = base.clone();
    let mut n = 2;
    while !used.insert(name.to_lowercase()) {
        name = format!("{base}~{n}");
        n += 1;
    }
    name
}

/// What stopped a copy: the file we read, or the place we write. The first is one file lost, the second ends the backup.
enum CopyError {
    Source(std::io::Error),
    Target(std::io::Error),
}

/// Copies one file to a new `to` and gives the copy the time `modified`, or the source's. Returns the source's size and time
/// as read, and the SHA-256 (hex) of the bytes copied. `durable`: the copy is on the card before this returns (a restore renames it over a save next). Whatever went
/// wrong, no part of a copy is left at `to`.
fn copy_file(from: &Path, to: &Path, modified: Option<u64>, durable: bool) -> Result<(u64, u64, String), CopyError> {
    use sha2::Digest;
    #[cfg(feature = "brick")]
    let _idle = crate::update::brick_io::IdleIo::enter().map_err(CopyError::Target)?;
    #[cfg(feature = "brick")]
    let mut pacer = crate::update::brick_io::Pacer::new();
    let mut src = std::fs::File::open(from).map_err(CopyError::Source)?;
    let meta = src.metadata().map_err(CopyError::Source)?;
    if let Some(parent) = to.parent() {
        std::fs::create_dir_all(parent).map_err(CopyError::Target)?;
    }
    // Made new, never through a link or over what lies there.
    let mut dst = {
        use std::os::unix::fs::OpenOptionsExt;
        std::fs::OpenOptions::new().write(true).create_new(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(to).map_err(CopyError::Target)?
    };
    let failed = |e: CopyError| {
        let _ = std::fs::remove_file(to);
        e
    };
    let mut buf = vec![0u8; 256 * 1024];
    let mut total = 0;
    let mut hash = sha2::Sha256::new();
    loop {
        let n = match src.read(&mut buf) {
            Ok(0) => break,
            Ok(n) => n,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(failed(CopyError::Source(e))),
        };
        hash.update(&buf[..n]);
        #[cfg(feature = "brick")]
        let written = pacer.write(&buf[..n], &mut dst);
        #[cfg(not(feature = "brick"))]
        let written = dst.write_all(&buf[..n]);
        written.map_err(|e| failed(CopyError::Target(e)))?;
        total += n as u64;
    }
    let time = modified.unwrap_or_else(|| seconds(&meta));
    // A file system that can't keep the time only makes the next comparison ask for the bytes.
    let _ = dst.set_modified(UNIX_EPOCH + Duration::from_secs(time));
    if durable {
        sync_seam(to).and_then(|()| dst.sync_all()).map_err(|e| failed(CopyError::Target(e)))?;
    }
    Ok((total, seconds(&meta), hash.finalize().iter().map(|b| format!("{b:02x}")).collect()))
}

#[cfg(test)]
thread_local! {
    /// Tests: every sync under this folder on this thread fails, as a card's writeback error (EIO) does.
    static SYNCS_FAIL_UNDER: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// Tests: makes every sync of a file or file system under `dir` on this thread fail with EIO (None: they work again).
#[cfg(test)]
fn syncs_fail_under(dir: Option<&Path>) {
    SYNCS_FAIL_UNDER.with(|d| *d.borrow_mut() = dir.map(Path::to_path_buf));
}

/// The test seam's answer for a sync of `path`; nothing in other builds.
fn sync_seam(path: &Path) -> std::io::Result<()> {
    #[cfg(test)]
    if SYNCS_FAIL_UNDER.with(|d| d.borrow().as_ref().is_some_and(|d| path.starts_with(d))) {
        return Err(std::io::Error::from_raw_os_error(libc::EIO));
    }
    let _ = path;
    Ok(())
}

/// Everything written to the file system of `fs` (a folder `path` on it, opened before the first copy) is on the card.
/// Err: the card said it isn't (a writeback error, EIO), and what was copied must not count as kept (the
/// answer used to be dropped). The same descriptor from the start: `syncfs` reports a writeback error only to descriptors
/// open when it happened.
fn flush(fs: &std::fs::File, path: &Path) -> std::io::Result<()> {
    sync_seam(path)?;
    // SAFETY: the descriptor is open for the length of the call.
    #[cfg(not(target_os = "emscripten"))]
    if unsafe { libc::syncfs(std::os::fd::AsRawFd::as_raw_fd(fs)) } != 0 {
        return Err(std::io::Error::last_os_error());
    }
    let _ = fs;
    Ok(())
}

/// Counts what was written and flushes `path`'s file system every `FLUSH_EVERY`.
#[derive(Default)]
struct Pace(u64);

impl Pace {
    fn wrote(&mut self, bytes: u64, fs: &std::fs::File, path: &Path) -> std::io::Result<()> {
        self.0 += bytes;
        if self.0 >= FLUSH_EVERY {
            self.0 = 0;
            flush(fs, path)?;
        }
        Ok(())
    }
}

/// Copies `items` from `storage` into a new dated folder under `root`. Whole or not at all: the folder gets its name when
/// everything is in it and flushed. A file that can't be read is left out and named in the list, so a dying card still
/// gives what it can; a place that can't be written ends it with nothing left behind.
pub fn create(storage: &Path, root: &Path, items: &[Item], reason: Reason, now: u64, app: &str, progress: &Progress) -> Result<SavesBackup, String> {
    if let Some((free, cluster)) = room(root) {
        let need = needed(items, cluster);
        if free < need {
            return Err(format!("Not enough space on the card: this needs {}, {} are free.", crate::storage::size(need), crate::storage::size(free)));
        }
    }
    // An older version's `.stignore` doesn't know the backup folder yet: told before the first copy, or Syncthing sends
    // these copies to every device (a file of the player's own is left alone).
    crate::sync::refresh_saves_ignore_in(&storage.join("roms"));
    // What a power cut left of an earlier one.
    for e in std::fs::read_dir(root).into_iter().flatten().flatten() {
        if e.file_name().to_string_lossy().starts_with(MAKING) {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
    let tmp = root.join(format!("{MAKING}{}", std::process::id()));
    std::fs::create_dir_all(&tmp).map_err(|e| format!("The backup couldn't be written ({e}). Nothing was changed."))?;
    // Open before the first copy and kept to the end: every flush asks the file system through it (`flush`).
    let fs = std::fs::File::open(&tmp).map_err(|e| format!("The backup couldn't be written ({e}). Nothing was changed."))?;
    progress.total.store(items.len(), Ordering::Relaxed);
    progress.done.store(0, Ordering::Relaxed);
    let made = (|| {
        let mut used = HashSet::new();
        let (mut held, mut unreadable) = (Vec::with_capacity(items.len()), Vec::new());
        let mut pace = Pace::default();
        for item in items {
            if progress.cancel.load(Ordering::Relaxed) {
                return Err("Stopped. No backup was made.".to_string());
            }
            let stored = stored_name(&item.path, &mut used);
            match copy_file(&storage.join(&item.path), &tmp.join(&stored), None, false) {
                Ok((bytes, modified, sha256)) => {
                    pace.wrote(bytes, &fs, &tmp).map_err(|e| format!("The backup couldn't be written ({e}). Nothing was changed."))?;
                    held.push(Item { path: item.path.clone(), stored, bytes, modified, sha256: Some(sha256) });
                }
                Err(CopyError::Source(e)) => {
                    eprintln!("backup: {}: {e}", item.path);
                    unreadable.push(item.path.clone());
                }
                Err(CopyError::Target(e)) => return Err(format!("The backup couldn't be written ({e}). Nothing was changed.")),
            }
            progress.done.fetch_add(1, Ordering::Relaxed);
        }
        let unsorted = Some(unsorted_on_card(storage, &held));
        let manifest = Manifest { version: 1, created: now, reason, app: app.to_string(), items: held, unreadable, unsorted };
        let json = serde_json::to_vec_pretty(&manifest).map_err(|e| format!("{MANIFEST}: {e}"))?;
        crate::fsutil::write_atomic(&tmp.join(MANIFEST), &json).map_err(|e| format!("The backup couldn't be written ({e}). Nothing was changed."))?;
        // Only a copy the card has whole gets its name: a writeback error here ends it like a failed write.
        flush(&fs, &tmp).map_err(|e| format!("The backup couldn't be written ({e}). Nothing was changed."))?;
        let dir = crate::backup::folder_name(root, now);
        std::fs::rename(&tmp, &dir).map_err(|e| format!("The backup couldn't be written ({e}). Nothing was changed."))?;
        if let Err(e) = flush(&fs, root) {
            let _ = std::fs::remove_dir_all(&dir);
            return Err(format!("The backup couldn't be written ({e}). Nothing was changed."));
        }
        Ok(SavesBackup { dir, manifest })
    })();
    if made.is_err() {
        let _ = std::fs::remove_dir_all(&tmp);
    }
    made
}

/// The saves backups under `root`, newest first; a folder without a readable list is none.
pub fn list(root: &Path) -> Vec<SavesBackup> {
    let Ok(rd) = std::fs::read_dir(root) else { return Vec::new() };
    let mut out: Vec<SavesBackup> = rd
        .flatten()
        .filter(|e| !e.file_name().to_string_lossy().starts_with('.'))
        .filter_map(|e| Some(SavesBackup { manifest: serde_json::from_slice(&std::fs::read(e.path().join(MANIFEST)).ok()?).ok()?, dir: e.path() }))
        .collect();
    out.sort_by(|a, b| b.manifest.created.cmp(&a.manifest.created).then(b.dir.cmp(&a.dir)));
    out
}

/// The page's first step of a restore: every file of the backup against what is on the card now.
#[derive(Clone, Debug, PartialEq)]
pub struct RestorePlan {
    pub dir: PathBuf,
    /// Not on the card.
    pub new: Vec<Item>,
    /// Older on the card than in the backup: replaced, after a copy.
    pub replace: Vec<Item>,
    /// Newer on the card, or just as old and different: stays. The backup keeps its copy.
    pub keep: Vec<String>,
    pub same: usize,
    /// Listed, and missing from the folder, changed in size, or a place a backup never writes; and the other files of a PSP
    /// save with such a file, which stay out with it.
    pub damaged: usize,
    pub free: Option<u64>,
    pub needed: u64,
    /// What lay in the place of every file that comes, by its path: the player's yes is for that. A file that isn't in it
    /// couldn't be looked at, or a game had it.
    pub seen: BTreeMap<String, outside::Lay>,
    /// The states that stay because the card has them, by path, of which the backup brings a picture or a note the card lacks.
    /// Those come only when the card's state holds what the backup's does (`shows_the_same`).
    pub shown: BTreeMap<String, Item>,
    /// The battery saves the backup has of a game, by the state whose note says that its exit couldn't write one.
    pub batteries: BTreeMap<String, Vec<Item>>,
    /// The PSP saves that come, by their folder.
    pub slots: BTreeMap<String, SlotPlan>,
    /// What only the player can assign. None of it is in `new` or `replace`; [`compare_as`] takes the answers.
    pub unsorted: Vec<Unsorted>,
    /// Stays in the backup: the player said so, or the card's own files of the game aren't sorted yet.
    pub waiting: Vec<String>,
    /// The groups ([`Unsorted::id`]) that come as the original's to a game with a patch beside it: that is written down first.
    pub originals: std::collections::BTreeSet<String>,
}

/// One PSP save that comes.
#[derive(Clone, Debug, PartialEq)]
pub struct SlotPlan {
    /// All of its files in the backup.
    pub items: Vec<Item>,
    /// What was on the card when the player said yes.
    pub here: Option<Vec<psp::Part>>,
}

/// The saves or the save states of one game in a backup that may be the original's or a patch's.
#[derive(Clone, Debug, PartialEq)]
pub struct Unsorted {
    /// `saves:roms/gba/Game`, `states:roms/savestates/gba/Game`: the common start of the files' names.
    pub id: String,
    pub group: Group,
    pub system: String,
    pub name: String,
    pub files: usize,
    /// The newest one's time.
    pub modified: u64,
    /// The patches for the game on the card: what each is called, and its key.
    pub editions: Vec<(String, String)>,
}

/// Whose the files of one [`Unsorted`] are.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Whose {
    /// Nobody said. They stay in the backup.
    Stay,
    Original,
    /// The patch with this key.
    Edition(String),
}

/// What the player said, by [`Unsorted::id`].
pub type Answers = BTreeMap<String, Whose>;

impl RestorePlan {
    pub fn fits(&self) -> bool {
        self.free.is_none_or(|f| f >= self.needed)
    }

    /// Nothing would change.
    pub fn nothing_to_do(&self) -> bool {
        self.new.is_empty() && self.replace.is_empty()
    }
}

fn same_bytes(a: &Path, b: &Path) -> bool {
    let (Ok(mut a), Ok(mut b)) = (std::fs::File::open(a), std::fs::File::open(b)) else { return false };
    let (mut x, mut y) = (vec![0u8; 64 * 1024], vec![0u8; 64 * 1024]);
    loop {
        let (Ok(n), true) = (a.read(&mut x), true) else { return false };
        if n == 0 {
            return b.read(&mut y).is_ok_and(|m| m == 0);
        }
        if b.read_exact(&mut y[..n]).is_err() || x[..n] != y[..n] {
            return false;
        }
    }
}

/// Whether the card's file `here`, of the listed size, holds what the backup holds: the same time is the same file (as
/// before: a compare of a card full of save states must not read them all); another time is compared by the list's
/// digest when it has one (one read of the card's file), else by the bytes of `held`.
fn same_content(here: &Path, held: &Path, item: &Item, now: u64) -> bool {
    // A PSP save's slot goes back whole or not at all: a file of it taken for "the same" by its time alone could put the
    // backup's other files beside a different payload; they are small, so always by their bytes.
    if now.abs_diff(item.modified) <= SAME_TIME && psp_slot(&item.path).is_none() {
        return true;
    }
    bytes_are(here, held, item)
}

/// The state whose picture (`slots::preview_path`), note (`slots::battery_unsaved`) or mark (`frozen::Mark`) `rel` is. Those
/// say something about that one state only, so they come with it or not at all.
fn state_of(rel: &str) -> Option<&str> {
    let state = [".png", UNSAVED, MARK].iter().find_map(|e| rel.strip_suffix(e))?;
    let name = state.rsplit('/').next().unwrap_or(state);
    (psp_slot(rel).is_none() && (name.contains(".pstate") || crate::sync_conflicts::state_stem(name).is_some())).then_some(state)
}

/// The game whose lock covers the file (`outside::lock_key`). None for what no single game has: memory cards of a console, the
/// PSP's slots, the folders of the emulators.
fn game_of(storage: &Path, rel: &str) -> Option<PathBuf> {
    if psp_slot(rel).is_some() || in_emulator_folder(rel) || rel.get(..10).is_some_and(|r| r.eq_ignore_ascii_case("roms/bios/")) {
        return None;
    }
    let rel = state_of(rel).unwrap_or(rel);
    // A copy beside a save goes with the save.
    let rel = if crate::fsutil::conflict_of(rel.rsplit('/').next()?).is_some() { rel.rsplit_once('.')?.0 } else { rel };
    let (at, states) = (storage.join(rel), storage.join("roms/savestates"));
    if let Some(base) = outside::game_of(&at) {
        return Some(base);
    }
    if at.starts_with(&states) {
        return Some(at.with_file_name(crate::sync_conflicts::state_stem(at.file_name()?.to_str()?)?));
    }
    outside::base_of_save(&states, &storage.join(if rel.starts_with("roms/") { "roms" } else { OWN_SAVES }), &at)
}

/// What lies in the place of `item`, which would go in, looked at under its game's lock. None: a game has it, or it can't be
/// read, or it isn't as `compare` found it any more.
fn look(storage: &Path, item: &Item, is_new: bool) -> Option<outside::Lay> {
    let lock = match game_of(storage, &item.path) {
        Some(base) => Some(outside::lock(&outside::data_dir(), &base).ok()??),
        None => None,
    };
    let to = storage.join(&item.path);
    let lay = outside::lay(&to, lock.as_ref().map(outside::Exclusion::of).as_ref()).ok()?;
    let same = if is_new { to.symlink_metadata().is_err() } else { !newer_here(&to, item) };
    same.then_some(lay)
}

/// What a Continue was played with, beside it.
const MARK: &str = ".mark";
/// Its exit couldn't write the battery save, so the one in the Continue is newer (`slots::battery_unsaved`).
const UNSAVED: &str = ".battery-unsaved";

/// Whether `rel` is a game's battery save: no state, no clock, and no copy beside a save.
fn is_battery(rel: &str) -> bool {
    let name = rel.rsplit('/').next().unwrap_or(rel).to_ascii_lowercase();
    !name.contains(".pstate") && !name.ends_with(".rtc") && crate::fsutil::conflict_of(&name).is_none() && state_of(rel).is_none() && is_save_name(&name)
}

/// Whether the note beside `state` still tells the truth here. It says that the state holds a newer battery save than the card,
/// and that was the card of then: only over that very save, or none where there was none, may the state win at the next start.
/// One that was played since, or came from elsewhere, stays the game's. Asked under the game's lock.
fn note_holds(plan: &RestorePlan, storage: &Path, state: &str) -> bool {
    let (Some(held), Some(game)) = (plan.batteries.get(state), saves_of(storage, state)) else { return false };
    if !held.iter().all(|i| bytes_are(&storage.join(&i.path), &plan.dir.join(&i.stored), i)) {
        return false;
    }
    let Some(here) = batteries_of(storage, &game) else { return false };
    here.iter().all(|rel| held.iter().any(|i| i.path == *rel))
}

/// The game whose battery saves the state `state` is played with: a core that keeps its moments apart (`.cores/<core>/` in the
/// console's folder, `armgba::state_base`) reads and writes the same save as the others.
fn saves_of(storage: &Path, state: &str) -> Option<PathBuf> {
    let game = game_of(storage, state)?;
    let apart = game.parent().and_then(Path::parent).filter(|d| d.file_name().is_some_and(|n| n.eq_ignore_ascii_case(".cores")));
    match apart.and_then(Path::parent) {
        Some(console) => Some(console.join(game.file_name()?)),
        None => Some(game),
    }
}

/// The battery saves on the card of the game whose states start with `game`, relative to `storage`. None: a folder can't be read.
fn batteries_of(storage: &Path, game: &Path) -> Option<Vec<String>> {
    let mut out = Vec::new();
    let below = game.strip_prefix(storage.join("roms/savestates")).ok()?;
    let mut parts = below.components();
    parts.next()?;
    let folders = parts.as_path().parent()?;
    for root in ["roms", OWN_SAVES] {
        let systems = match std::fs::read_dir(storage.join(root)) {
            Ok(all) => all,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(_) => return None,
        };
        for system in systems {
            let dir = system.ok()?.path().join(folders);
            // Another console's folder has nothing of this game, whatever is called the same in there.
            if game_of(storage, dir.join("x.srm").strip_prefix(storage).ok()?.to_str()?).as_deref().and_then(Path::parent) != game.parent() {
                continue;
            }
            let files = match std::fs::read_dir(&dir) {
                Ok(files) => files,
                Err(e) if matches!(e.kind(), std::io::ErrorKind::NotFound | std::io::ErrorKind::NotADirectory) => continue,
                Err(_) => return None,
            };
            for file in files {
                let path = file.ok()?.path();
                let Some(rel) = path.strip_prefix(storage).ok().and_then(Path::to_str) else { continue };
                if is_battery(rel) && game_of(storage, rel).as_deref() == Some(game) {
                    out.push(rel.to_string());
                }
            }
        }
    }
    Some(out)
}

/// The group of old shared files that `rel` would be in, the common start of their names, and the rest.
fn place_of(rel: &str) -> Option<(Group, &str, &str)> {
    let name = rel.rfind('/')? + 1;
    if rel.strip_prefix("roms/savestates/").is_some_and(|r| r.contains('/')) {
        let at = name + rel[name..].find(".pstate")?;
        return (at > name).then(|| (Group::States, &rel[..at], &rel[at..]));
    }
    game_save(rel).filter(|s| s.psp_slot.is_none())?;
    let end = softpatch::SAVE_ENDS.iter().find(|e| rel.ends_with(**e))?;
    let at = rel.len() - end.len();
    (at > name).then(|| (Group::Saves, &rel[..at], &rel[at..]))
}

fn id_of(group: Group, base: &str) -> String {
    format!("{}:{base}", if group == Group::Saves { "saves" } else { "states" })
}

/// The console and the name of the game whose files start with `base`.
fn game_at(base: &str) -> (&str, &str) {
    let below = base.strip_prefix("roms/savestates/").or_else(|| base.split_once('/').map(|(_, r)| r)).unwrap_or(base);
    (below.split('/').next().unwrap_or(""), base.rsplit('/').next().unwrap_or(""))
}

/// The games with patches on the card, by console and name.
#[derive(Default)]
struct Patched(HashMap<(String, String), Vec<PathBuf>>);

impl Patched {
    fn of(storage: &Path, systems: &HashSet<String>) -> Patched {
        let mut out: HashMap<(String, String), Vec<PathBuf>> = HashMap::new();
        for system in systems {
            let mut folders = vec![(storage.join("roms").join(system), 0)];
            while let Some((dir, depth)) = folders.pop() {
                for e in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
                    let path = e.path();
                    if e.file_name().to_str().is_none_or(|n| n.starts_with('.')) {
                        continue;
                    }
                    if e.file_type().is_ok_and(|t| t.is_dir()) {
                        if depth < 8 {
                            folders.push((path, depth + 1));
                        }
                        continue;
                    }
                    let (Some(_), Some(stem)) = (softpatch::Format::of(&path), path.file_stem().and_then(|s| s.to_str())) else { continue };
                    let is_patches = |d: Option<&Path>| d.and_then(|d| d.file_name()).is_some_and(|n| n.eq_ignore_ascii_case(softpatch::PATCHES_DIR));
                    // Beside the game, in `patches/`, or in the game's own folder in there.
                    let (games, stem) = match dir.parent() {
                        Some(up) if is_patches(Some(&dir)) => (up, stem),
                        Some(up) if is_patches(Some(up)) => (up.parent().unwrap_or(up), dir.file_name().and_then(|n| n.to_str()).unwrap_or(stem)),
                        _ => (dir.as_path(), stem),
                    };
                    let roms = out.entry((system.clone(), stem.to_string())).or_default();
                    let known = roms.iter().any(|r| r.parent() == Some(games));
                    if !known {
                        let is_game = |p: &Path| {
                            p.file_stem().and_then(|s| s.to_str()) == Some(stem)
                                && softpatch::Format::of(p).is_none()
                                && p.extension().and_then(|e| e.to_str()).is_some_and(|e| !is_save_name(&format!("x.{e}")))
                                && softpatch::is_patchable(p, &[])
                        };
                        let there = std::fs::read_dir(games).into_iter().flatten().flatten().map(|e| e.path()).find(|p| is_game(p));
                        roms.push(there.unwrap_or_else(|| games.join(format!("{stem}.rom"))));
                    }
                }
            }
        }
        Patched(out)
    }

    fn roms(&self, base: &str) -> &[PathBuf] {
        let (system, name) = game_at(base);
        self.0.get(&(system.to_string(), name.to_string())).map_or(&[], Vec::as_slice)
    }

    /// What each patch for the game is called, its key and its files.
    fn editions(&self, base: &str) -> Vec<(String, String, Vec<PathBuf>)> {
        let mut out: Vec<(String, String, Vec<PathBuf>)> = Vec::new();
        for e in self.roms(base).iter().flat_map(|rom| softpatch::find_all(rom)) {
            if let Some(key) = softpatch::patch_key(&e.files) {
                if !out.iter().any(|(_, k, _)| *k == key) {
                    out.push((e.label, key, e.files));
                }
            }
        }
        out
    }

    /// Whether the card's own files at `base` aren't sorted yet. What can't be read counts as that.
    fn open_here(&self, places: &Result<softpatch::Places, String>, storage: &Path, group: Group, base: &str) -> bool {
        let at = storage.join(base);
        let roms = self.roms(base);
        let Ok(places) = places else { return !roms.is_empty() };
        let open = |rom: &Path, stack: &[PathBuf]| places.open(group, &at, rom, stack).unwrap_or(true);
        if roms.is_empty() { open(&storage.join(format!("{base}.rom")), &[]) } else { roms.iter().any(|rom| open(rom, &softpatch::legacy_stack(rom))) }
    }
}

/// The consoles of `items` that a patch could be about.
fn systems_of(items: &[Item]) -> HashSet<String> {
    items.iter().filter_map(|i| place_of(&i.path)).map(|(_, base, _)| game_at(base).0.to_string()).collect()
}

/// [`Manifest::unsorted`] for `items` of the card now.
fn unsorted_on_card(storage: &Path, items: &[Item]) -> Vec<String> {
    let (patched, places) = (Patched::of(storage, &systems_of(items)), softpatch::Places::read(&own_data(storage)));
    let groups: std::collections::BTreeSet<(Group, &str)> = items.iter().filter_map(|i| place_of(&i.path)).map(|(g, b, _)| (g, b)).filter(|(_, b)| !softpatch::is_edition_stem(game_at(b).1)).collect();
    groups.into_iter().filter(|(g, b)| patched.open_here(&places, storage, *g, b)).map(|(g, b)| id_of(g, b)).collect()
}

/// The backup's files at the names they would get on this card, as far as it is said whose they are.
#[derive(Default)]
struct Sorted {
    items: Vec<Item>,
    unsorted: Vec<Unsorted>,
    waiting: Vec<String>,
    /// Files of a group that nobody has to be asked about, because all of it is on the card.
    same: usize,
    originals: std::collections::BTreeSet<String>,
}

/// Decides for each group of `items` (whole files of the backup, at places it may write) whose it is, before any time is
/// compared: the newest of two files says nothing about which game made it.
fn sort(backup: &Path, storage: &Path, unsorted: Option<&[String]>, items: Vec<Item>, answers: &Answers) -> Sorted {
    let mut out = Sorted::default();
    let (patched, places) = (Patched::of(storage, &systems_of(&items)), softpatch::Places::read(&own_data(storage)));
    let mut groups: BTreeMap<(Group, String), Vec<Item>> = BTreeMap::new();
    // What else says that a game was played with a patch: a mark, or files of a patched edition here or on the card.
    let mut hints: HashSet<(String, String)> = HashSet::new();
    let mark_of = |i: &Item| std::fs::read(backup.join(&i.stored)).ok().and_then(|b| serde_json::from_slice::<crate::frozen::Mark>(&b).ok());
    let mut edition_files: HashSet<(Group, String)> = HashSet::new();
    for item in items {
        let Some((group, base, end)) = place_of(&item.path) else {
            out.items.push(item);
            continue;
        };
        let (system, name) = game_at(base);
        if softpatch::is_edition_stem(name) {
            hints.insert((system.to_string(), name[..name.rfind(".patch-").unwrap_or(0)].to_string()));
            edition_files.insert((group, base.to_string()));
            out.items.push(item);
            continue;
        }
        if group == Group::States && end == softpatch::MARK_END && mark_of(&item).is_none_or(|m| m.patches.is_some_and(|p| p != 0)) {
            hints.insert((system.to_string(), name.to_string()));
        }
        groups.entry((group, base.to_string())).or_default().push(item);
    }
    let mut editions_in: HashMap<PathBuf, Vec<String>> = HashMap::new();
    for ((group, base), members) in groups {
        let (system, name) = game_at(&base);
        let id = id_of(group, &base);
        let is_mark = |i: &Item| i.path.ends_with(softpatch::MARK_END);
        let named = |stem: &str, i: &Item| format!("{}{stem}{}", &base[..base.len() - name.len()], &i.path[base.len()..]);
        let mut edition_here = |rel: &str| {
            let dir = storage.join(rel).parent().map(Path::to_path_buf).unwrap_or_default();
            let there = editions_in.entry(dir).or_insert_with_key(|dir| {
                let names = std::fs::read_dir(dir).into_iter().flatten().flatten().filter_map(|e| e.file_name().into_string().ok());
                names.filter_map(|n| n.match_indices('.').map(|(at, _)| n[..at].to_string()).find(|s| softpatch::is_edition_stem(s))).collect()
            });
            there.iter().any(|s| softpatch::is_patch_save_stem(s, name))
        };
        let unclear = match unsorted {
            Some(list) => list.contains(&id),
            None => {
                let hinted = hints.contains(&(system.to_string(), name.to_string())) || hints.iter().any(|(s, n)| s == system && name.len() > n.len() && softpatch::is_patch_save_stem(&format!("{n}.patch-00000000"), name));
                hinted || !patched.roms(&base).is_empty() || edition_here(&base)
            }
        };
        let open = patched.open_here(&places, storage, group, &base);
        if !unclear && !open {
            if !patched.roms(&base).is_empty() {
                out.originals.insert(id);
            }
            out.items.extend(members);
            continue;
        }
        let editions = patched.editions(&base);
        let all_at = |stem: &str| {
            members.iter().any(|i| !is_mark(i))
                && members.iter().filter(|i| !is_mark(i)).all(|i| {
                    let here = storage.join(named(stem, i));
                    here.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() == i.bytes) && bytes_are(&here, &backup.join(&i.stored), i)
                })
        };
        if all_at(name) || editions.iter().any(|(_, key, _)| all_at(&softpatch::stem_with_key(name, key))) {
            out.same += members.len();
            continue;
        }
        // Not beside files of which nobody knows either.
        if open {
            out.waiting.extend(members.into_iter().map(|i| i.path));
            continue;
        }
        let free: Vec<_> = editions.into_iter().filter(|(_, key, _)| !edition_files.contains(&(group, format!("{}{}", &base[..base.len() - name.len()], softpatch::stem_with_key(name, key))))).collect();
        let whose = match answers.get(&id) {
            Some(Whose::Edition(key)) => free.iter().find(|(_, k, _)| k == key).map(|(_, key, files)| (softpatch::stem_with_key(name, key), crate::frozen::patch_stack_of(files))),
            Some(Whose::Original) => Some((name.to_string(), 0)),
            Some(Whose::Stay) => {
                out.waiting.extend(members.into_iter().map(|i| i.path));
                continue;
            }
            None => None,
        };
        let Some((stem, stack)) = whose else {
            out.unsorted.push(Unsorted {
                id,
                group,
                system: system.to_string(),
                name: name.to_string(),
                files: members.iter().filter(|i| !is_mark(i)).count(),
                modified: members.iter().map(|i| i.modified).max().unwrap_or(0),
                editions: free.into_iter().map(|(label, key, _)| (label, key)).collect(),
            });
            continue;
        };
        if stem == name {
            out.originals.insert(id);
        }
        for mut item in members {
            // A mark that says something else would keep the Continue from being loaded, and one without a mark is taken.
            if is_mark(&item) && mark_of(&item).is_none_or(|m| m.patches.is_some_and(|p| p != stack)) {
                continue;
            }
            if item.sha256.is_none() {
                item.sha256 = crate::signed_data::sha256_file(&backup.join(&item.stored)).ok();
            }
            item.path = named(&stem, &item);
            out.items.push(item);
        }
    }
    out
}

/// Whether the file `here` holds what the backup's file `held` does.
fn bytes_are(here: &Path, held: &Path, item: &Item) -> bool {
    match &item.sha256 {
        Some(digest) => crate::signed_data::sha256_file(here).is_ok_and(|h| h.eq_ignore_ascii_case(digest)),
        None => same_bytes(here, held),
    }
}

pub fn compare(backup: &Path, storage: &Path, root: &Path) -> Result<RestorePlan, String> {
    compare_as(backup, storage, root, &Answers::new())
}

/// [`compare`] with what the player said about [`RestorePlan::unsorted`].
pub fn compare_as(backup: &Path, storage: &Path, root: &Path, answers: &Answers) -> Result<RestorePlan, String> {
    let manifest: Manifest = serde_json::from_slice(&std::fs::read(backup.join(MANIFEST)).map_err(|e| format!("{MANIFEST}: {e}"))?)
        .map_err(|e| format!("The backup's list can't be read ({e}). Nothing was changed."))?;
    let mut plan = RestorePlan { dir: backup.to_path_buf(), new: Vec::new(), replace: Vec::new(), keep: Vec::new(), same: 0, damaged: 0, free: None, needed: 0, seen: BTreeMap::new(), shown: BTreeMap::new(), batteries: BTreeMap::new(), slots: BTreeMap::new(), unsorted: Vec::new(), waiting: Vec::new(), originals: Default::default() };
    // PSP save slots of which the backup lacks a file: one that couldn't be read when it was made, or one refused below.
    let mut broken: HashSet<String> = manifest.unreadable.iter().filter_map(|p| psp_slot(p)).map(str::to_string).collect();
    let mut whole_ones = Vec::new();
    for mut item in manifest.items {
        item.path = outside::own_spelling(&item.path);
        // An older version took these too. They stay in the backup, which is as whole as it was.
        if is_psp_system(&item.path) {
            continue;
        }
        let stored_ok = item.stored.starts_with("files/") && Path::new(&item.stored).components().all(|c| matches!(c, std::path::Component::Normal(_)));
        if !wanted(&item.path) || !stored_ok || !backup.join(&item.stored).symlink_metadata().is_ok_and(|m| m.is_file() && m.len() == item.bytes) {
            plan.damaged += 1;
            broken.insert(whole(&item.path).to_string());
            continue;
        }
        whole_ones.push(item);
    }
    let sorted = sort(backup, storage, manifest.unsorted.as_deref(), whole_ones, answers);
    (plan.unsorted, plan.waiting, plan.same, plan.originals) = (sorted.unsorted, sorted.waiting, sorted.same, sorted.originals);
    for state in sorted.items.iter().filter_map(|i| i.path.strip_suffix(UNSAVED)) {
        let game = saves_of(storage, state);
        let of_it = sorted.items.iter().filter(|i| is_battery(&i.path) && game.is_some() && game_of(storage, &i.path) == game);
        plan.batteries.insert(state.to_string(), of_it.cloned().collect());
    }
    // A state before what belongs to it.
    let (beside, mut items): (Vec<Item>, Vec<Item>) = sorted.items.into_iter().partition(|i| state_of(&i.path).is_some());
    items.extend(beside);
    let mut comes: HashSet<String> = HashSet::new();
    let mut same: HashMap<String, Item> = HashMap::new();
    let mut slot_items: BTreeMap<String, Vec<Item>> = BTreeMap::new();
    for item in items {
        let held = backup.join(&item.stored);
        if let Some(slot) = psp_slot(&item.path) {
            slot_items.entry(slot.to_string()).or_default().push(item.clone());
        }
        let here = storage.join(&item.path);
        // A picture or a note without its state coming: only for the same state, and only where there is none.
        let alone = state_of(&item.path).filter(|s| !comes.contains(*s) && !broken.contains(*s));
        let Ok(m) = here.symlink_metadata() else {
            if let Some(state) = alone {
                match same.get(state) {
                    Some(held) => _ = plan.shown.insert(state.to_string(), held.clone()),
                    None => {
                        plan.keep.push(item.path);
                        continue;
                    }
                }
            }
            comes.insert(item.path.clone());
            plan.new.push(item);
            continue;
        };
        let now = seconds(&m);
        // The one that is here shows the state that goes.
        if m.is_file() && state_of(&item.path).is_some_and(|s| comes.contains(s)) {
            plan.replace.push(item);
            continue;
        }
        if !m.is_file() {
            plan.keep.push(item.path);
        } else if m.len() == item.bytes && same_content(&here, &held, &item, now) {
            plan.same += 1;
            same.insert(item.path.clone(), item);
        } else if alone.is_some() || now + SAME_TIME >= item.modified {
            plan.keep.push(item.path);
        } else {
            comes.insert(item.path.clone());
            plan.replace.push(item);
        }
    }
    // A PSP save the backup doesn't hold whole stays out whole: PARAM.SFO and the pictures without their data, or beside
    // another save's data, are a save the game never wrote.
    plan.damaged += hold_slots(&mut plan.new, &mut plan.replace, &broken).len();
    // A PSP save with a file that stays (newer on the card) stays whole: no older DATA.BIN beside a newer PARAM.SFO.
    let held: HashSet<String> = plan.keep.iter().map(|p| whole(p).to_string()).collect();
    let more = hold_slots(&mut plan.new, &mut plan.replace, &held);
    plan.keep.extend(more);
    // The card's folder of a PSP save goes as a whole, so every file in it counts, also one the backup doesn't have.
    let mut held: HashSet<String> = HashSet::new();
    let coming: HashSet<String> = plan.new.iter().chain(&plan.replace).filter_map(|i| psp_slot(&i.path)).map(str::to_string).collect();
    for (slot, items) in slot_items.into_iter().filter(|(slot, _)| coming.contains(slot)) {
        let at = storage.join(&slot);
        let newest = items.iter().map(|i| i.modified).max().unwrap_or(0);
        let extra = |p: &psp::Part| !items.iter().any(|i| i.path[slot.len() + 1..].eq_ignore_ascii_case(&p.path));
        let newer = |p: &psp::Part| at.join(&p.path).symlink_metadata().map_or(true, |m| seconds(&m) + SAME_TIME >= newest);
        match psp::parts_of(&at) {
            Ok(here) if here.as_ref().is_none_or(|h| psp::all_known(h) && !h.iter().any(|p| extra(p) && newer(p))) => _ = plan.slots.insert(slot, SlotPlan { items, here }),
            other => {
                eprintln!("backup: {} stays: {}", at.display(), other.err().map_or_else(|| "files that the backup doesn't know".to_string(), |e| e.to_string()));
                held.insert(slot);
            }
        }
    }
    let more = hold_slots(&mut plan.new, &mut plan.replace, &held);
    plan.keep.extend(more);
    for (is_new, item) in plan.new.iter().map(|i| (true, i)).chain(plan.replace.iter().map(|i| (false, i))) {
        if psp_slot(&item.path).is_none() && state_of(&item.path).is_none() {
            if let Some(lay) = look(storage, item, is_new) {
                plan.seen.insert(item.path.clone(), lay);
            }
        }
    }
    // The copies of what is replaced go to `root`, the new versions in place. Both on one card is the common case, counted so.
    if let Some((free, cluster)) = room(root) {
        plan.free = Some(free);
        plan.needed = needed(&plan.new, cluster) + 2 * needed(&plan.replace, cluster);
        // A PSP save is written whole beside the old one, which is copied whole.
        let replaced: HashSet<&str> = plan.replace.iter().map(|i| i.path.as_str()).collect();
        let comes: HashSet<&str> = plan.new.iter().map(|i| i.path.as_str()).chain(replaced.iter().copied()).collect();
        for (slot, s) in &plan.slots {
            let more = s.items.iter().filter(|i| !comes.contains(i.path.as_str())).map(|i| i.bytes);
            let copied = s.here.iter().flatten().filter(|p| !replaced.contains(format!("{slot}/{}", p.path).as_str())).map(|p| p.bytes);
            plan.needed += more.chain(copied).map(|b| b.div_ceil(cluster) * cluster + cluster).sum::<u64>();
        }
    }
    Ok(plan)
}

/// What a file is part of: its PSP save slot, else itself.
fn whole(path: &str) -> &str {
    psp_slot(path).unwrap_or(path)
}

/// Takes the files of the PSP save slots in `held` out of `new` and `replace`: the game reads a slot's files together, so a
/// slot of which one file stays on the card stays whole. The same for what belongs to a state in `held`. The paths taken out,
/// for `keep`.
fn hold_slots(new: &mut Vec<Item>, replace: &mut Vec<Item>, held: &HashSet<String>) -> Vec<String> {
    let mut out = Vec::new();
    if held.is_empty() {
        return out;
    }
    for list in [new, replace] {
        list.retain(|i| {
            let hold = psp_slot(&i.path).or_else(|| state_of(&i.path)).is_some_and(|s| held.contains(s));
            if hold {
                out.push(i.path.clone());
            }
            !hold
        });
    }
    out
}

/// Whether the file at `to` is no older than the backup's copy now, by `compare`'s rule (or isn't a file any more): it is kept.
/// One that went away is no reason to keep anything.
fn newer_here(to: &Path, item: &Item) -> bool {
    to.symlink_metadata().is_ok_and(|m| !m.is_file() || seconds(&m) + SAME_TIME >= item.modified)
}

/// What a restore did.
#[derive(Clone, Debug, PartialEq)]
pub struct Restored {
    pub put: usize,
    pub replaced: usize,
    pub kept: usize,
    /// Still in the backup, because it isn't said whose they are ([`RestorePlan::waiting`]).
    pub waiting: usize,
    pub failed: Vec<String>,
    pub stopped: bool,
    /// Holds what was replaced.
    pub before: Option<SavesBackup>,
}

/// The files that a restore replaces, in pocket-ui's own folder until all of them are in their places.
const SWAPS: &str = "saves-on-the-way.json";

/// Finishes or takes back what a restore was replacing when it was cut off (`fsutil::swap_save`), before anybody reads a save.
/// An error: the card gives no answer about one of them. Ok(true): there was something.
pub fn finish_swaps(data: &Path) -> Result<bool, String> {
    use crate::fsutil::Kept;
    let file = data.join(SWAPS);
    let list: Vec<PathBuf> = match crate::fsutil::read_kept(&file) {
        Kept::Good(list) | Kept::Restored(list) => list,
        Kept::Missing => return Ok(false),
        // Every one of them is in the copy from before the restore as well, and a game's own start looks after its battery save.
        Kept::Damaged => {
            eprintln!("backup: {} is damaged and says nothing", file.display());
            Vec::new()
        }
        Kept::Unclear(_) => return Err(format!("{}: {}", file.display(), crate::fsutil::log_line("the card gives no answer"))),
    };
    let mut open = Vec::new();
    let mut trouble = None;
    for path in list {
        // On a card that isn't in: it waits, and stops nobody.
        if !path.parent().is_some_and(Path::is_dir) {
            open.push(path);
        } else if let Err(e) = crate::fsutil::settle_save(&path) {
            trouble = trouble.or(Some(format!("{}: {e}", path.display())));
            open.push(path);
        }
    }
    write_swaps(data, &open)?;
    trouble.map_or(Ok(true), Err)
}

fn write_swaps(data: &Path, list: &[PathBuf]) -> Result<(), String> {
    let file = data.join(SWAPS);
    let failed = |e: std::io::Error| format!("{}: {e}", file.display());
    if list.is_empty() { remove_kept(&file).map_err(failed) } else { write_kept(&file, list).map_err(failed) }
}

/// A list that has to be on the card before the next step, with its copy.
fn write_kept(file: &Path, list: &[PathBuf]) -> std::io::Result<()> {
    let dir = file.parent().unwrap_or(Path::new("."));
    crate::fsutil::create_dir_all_checked(dir)?;
    crate::fsutil::write_json_checked(file, list)
}

fn remove_kept(file: &Path) -> std::io::Result<()> {
    let mut gone = false;
    // The copy first: alone it would be taken for the list.
    for f in [crate::fsutil::backup_path(file), file.to_path_buf()] {
        match std::fs::remove_file(&f) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(e),
            Ok(()) => gone = true,
        }
    }
    if gone { crate::fsutil::sync_dir_checked(file.parent().unwrap_or(Path::new("."))) } else { Ok(()) }
}

/// [`restore`] with nobody else at the saves: Syncthing stands still, or has its folders below `storage` paused, until the last
/// file is in its place, and the save history is locked. Refused when Syncthing can't be kept away.
pub fn restore_undisturbed(plan: &RestorePlan, storage: &Path, root: &Path, history: &Path, now: u64, app: &str, progress: &Progress) -> Result<Restored, String> {
    #[cfg(target_os = "linux")]
    let hold = {
        let pending = !matches!(crate::save_history::pending_restore_paths(history), Ok(None));
        crate::sync::hold_for_restore(&[storage], pending)?
    };
    let done = crate::save_history::guard_external_save_write(history, |why| why, |_| restore(plan, storage, root, now, app, progress));
    // An older restore that still has to be finished keeps its own hold.
    #[cfg(target_os = "linux")]
    hold.finish(!matches!(crate::save_history::pending_restore_paths(history), Ok(None)));
    done
}

/// Puts a compared backup back. A file goes in under a temporary name, synced, and is renamed, so a power cut leaves the
/// old or the new one. A file that can't be written (a name exFAT refuses), can't be synced, or no longer has the size the
/// backup's list gives (changed since the comparison) is named in the result and the others go on.
pub fn restore(plan: &RestorePlan, storage: &Path, root: &Path, now: u64, app: &str, progress: &Progress) -> Result<Restored, String> {
    // The save may have changed since the comparison (Syncthing, another game): what is newer now stays, with the rest of
    // its PSP save slot (`hold_slots`).
    let mut new: Vec<Item> = plan.new.clone();
    let states: HashSet<String> = plan.new.iter().chain(&plan.replace).filter(|i| state_of(&i.path).is_none()).map(|i| i.path.clone()).collect();
    let with_state = |i: &Item| state_of(&i.path).is_some_and(|s| states.contains(s));
    let (mut replace, newer): (Vec<Item>, Vec<Item>) = plan.replace.iter().cloned().partition(|i| with_state(i) || !newer_here(&storage.join(&i.path), i));
    let held: HashSet<String> = newer.iter().map(|i| whole(&i.path).to_string()).collect();
    let mut kept = plan.keep.len() + newer.len() + hold_slots(&mut new, &mut replace, &held).len();
    // The PSP's saves for this restore alone, from before the copy of what is there until the last folder is in its place.
    let data = own_data(storage);
    let slot_of = |i: &Item| psp_slot(&i.path).filter(|s| plan.slots.contains_key(*s)).map(str::to_string);
    let mut coming: HashSet<String> = new.iter().chain(&replace).filter_map(slot_of).collect();
    let mut lost: Vec<String> = Vec::new();
    let alone = if coming.is_empty() {
        None
    } else {
        let alone = match psp::alone(&data, Duration::from_secs(2)) {
            Ok(Some(alone)) => psp::finish_holding(&data, &alone).map(|_| alone),
            Ok(None) => Err(crate::save_copy::SAVES_IN_USE.to_string()),
            Err(e) => Err(e.to_string()),
        };
        match alone {
            Ok(alone) => Some(alone),
            Err(why) => {
                eprintln!("backup: the PSP's saves stay as they are: {why}");
                lost = hold_slots(&mut new, &mut replace, &std::mem::take(&mut coming));
                None
            }
        }
    };
    // Only what the player said yes to goes.
    let changed: HashSet<String> = coming.iter().filter(|s| !psp::parts_of(&storage.join(s)).is_ok_and(|now| now == plan.slots[*s].here)).cloned().collect();
    kept += hold_slots(&mut new, &mut replace, &changed).len();
    coming.retain(|s| !changed.contains(s));
    let mut leaves: Vec<Item> = replace.iter().filter(|i| slot_of(i).is_none()).cloned().collect();
    let plain = |path: String| Item { path, stored: String::new(), bytes: 0, modified: 0, sha256: None };
    for slot in &coming {
        leaves.extend(plan.slots[slot].here.iter().flatten().map(|p| Item { bytes: p.bytes, ..plain(format!("{slot}/{}", p.path)) }));
    }
    // A mark that goes because the Continue that comes has none.
    for item in new.iter().chain(&replace).filter(|i| i.path.ends_with(".pstate.auto.z")) {
        let mark = format!("{}{MARK}", item.path);
        if !leaves.iter().any(|i| i.path == mark) && storage.join(&mark).is_file() {
            leaves.push(plain(mark));
        }
    }
    let before = if leaves.is_empty() {
        None
    } else {
        let b = create(storage, root, &leaves, Reason::BeforeRestore, now, app, progress)?;
        // What could not be copied away is not overwritten, nor the rest of its PSP save slot.
        let (keep, unreadable): (Vec<Item>, Vec<Item>) = std::mem::take(&mut replace).into_iter().partition(|i| !b.manifest.unreadable.contains(&i.path));
        replace = keep;
        let held: HashSet<String> = b.manifest.unreadable.iter().map(|p| whole(state_of(p).filter(|_| p.ends_with(MARK)).unwrap_or(p)).to_string()).collect();
        kept += unreadable.len() + hold_slots(&mut new, &mut replace, &held).len();
        for list in [&mut new, &mut replace] {
            list.retain(|i| {
                let stays = held.contains(&i.path);
                kept += usize::from(stays);
                !stays
            });
        }
        Some(b)
    };
    // Written down before the first one moves. When the card doesn't confirm that, none of them moves; what is missing comes back.
    finish_swaps(&data)?;
    let swaps: Vec<PathBuf> = replace.iter().filter(|i| psp_slot(&i.path).is_none() && outside::base_of(&storage.join(&i.path)).is_none()).map(|i| storage.join(&i.path)).collect();
    let mut swaps_open = false;
    let unwritten = !swaps.is_empty() && write_swaps(&data, &swaps).map_err(|e| eprintln!("backup: {e}")).is_err();
    // What the copy of each of them holds: only that very file is replaced.
    let copied: HashMap<&str, &str> = before.iter().flat_map(|b| &b.manifest.items).filter_map(|i| Some((i.path.as_str(), i.sha256.as_deref()?))).collect();
    let all: Vec<&Item> = new.iter().chain(&replace).collect();
    progress.total.store(all.len(), Ordering::Relaxed);
    progress.done.store(0, Ordering::Relaxed);
    let (mut put, mut replaced, mut failed, mut stopped) = (0, 0, lost, false);
    let mut noted: HashSet<String> = HashSet::new();
    // Names this restore has put back: one that is "there already" because of them is a twin on a file system without case.
    let mut back: HashSet<String> = HashSet::new();
    // A PSP save is one slot folder of files the game reads together (`DATA.BIN`, `PARAM.SFO`): all of them are copied and
    // checked before the first is renamed, and a stop waits for the slot. Every other file is a unit of its own.
    // So are a state, its picture and its note; the state comes first. A picture and a note that come to a state that stays are
    // one as well.
    let mut units: Vec<Vec<usize>> = Vec::new();
    let mut unit_of: HashMap<&str, usize> = HashMap::new();
    for (i, item) in all.iter().enumerate() {
        let own = state_of(&item.path);
        let at = *unit_of.entry(own.unwrap_or_else(|| whole(&item.path))).or_insert_with(|| {
            units.push(Vec::new());
            units.len() - 1
        });
        match own {
            Some(_) => units[at].push(i),
            None if psp_slot(&item.path).is_some() => units[at].push(i),
            None => units[at].insert(0, i),
        }
    }
    // The saves before the states: whether a state's note holds is a question about the save that lies there then.
    units.sort_by_key(|u| all[u[0]].path.contains(".pstate"));
    /// Why a unit was not put back as a whole.
    enum Left {
        /// There now, or newer now: it stays (`twin`: a name this restore just put back, on a file system without case).
        Stays { twin: bool },
        Failed,
    }
    for unit in units {
        if progress.cancel.load(Ordering::Relaxed) {
            stopped = true;
            break;
        }
        // Nothing of a game changes while it plays, and none starts until the unit is there.
        let lock = match game_of(storage, &all[unit[0]].path) {
            Some(base) => match outside::lock_soon(&outside::data_dir(), &base) {
                Ok(Some(lock)) => Some(lock),
                other => {
                    eprintln!("backup: {}: {}", all[unit[0]].path, other.err().map_or_else(|| crate::save_copy::SAVES_IN_USE.to_string(), |e| e.to_string()));
                    failed.extend(unit.iter().map(|&i| all[i].path.clone()));
                    progress.done.fetch_add(unit.len(), Ordering::Relaxed);
                    continue;
                }
            },
            None => None,
        };
        let exclusion = lock.as_ref().map(outside::Exclusion::of);
        let (unit, stale): (Vec<usize>, Vec<usize>) = unit.into_iter().partition(|&i| all[i].path.strip_suffix(UNSAVED).is_none_or(|state| note_holds(plan, storage, state)));
        kept += stale.len();
        progress.done.fetch_add(stale.len(), Ordering::Relaxed);
        if unit.is_empty() {
            continue;
        }
        let first = all[unit[0]];
        let count = |put: &mut usize, replaced: &mut usize| unit.iter().for_each(|&i| if i < new.len() { *put += 1 } else { *replaced += 1 });
        // The original's from now on, before the first file of it lies there: else the next start would ask whose it is.
        if let Some((group, base, _)) = place_of(&first.path).filter(|(g, b, _)| plan.originals.contains(&id_of(*g, b))) {
            if !noted.contains(&id_of(group, base)) {
                match softpatch::Places::note_original(&data, group, &storage.join(base)) {
                    Ok(true) => _ = noted.insert(id_of(group, base)),
                    said => {
                        eprintln!("backup: {}: {}", first.path, said.err().unwrap_or_else(|| "the game's own files are being sorted".into()));
                        failed.extend(unit.iter().map(|&i| all[i].path.clone()));
                        progress.done.fetch_add(unit.len(), Ordering::Relaxed);
                        continue;
                    }
                }
            }
        }
        if let (Some(slot), Some(alone)) = (slot_of(first), &alone) {
            let s = &plan.slots[&slot];
            // Everything that goes is in the copy, as it was compared.
            let copied_all = s.here.iter().flatten().all(|p| copied.get(format!("{slot}/{}", p.path).as_str()).is_some_and(|c| c.eq_ignore_ascii_case(&p.sha256)));
            let items: Vec<&Item> = s.items.iter().collect();
            match if copied_all { psp::put(&data, alone, &storage.join(&slot), s.here.as_deref(), &items, &plan.dir) } else { Ok(psp::Lies::Other) } {
                Ok(psp::Lies::New) => count(&mut put, &mut replaced),
                Ok(_) => kept += unit.len(),
                Err(why) => {
                    eprintln!("backup: {slot}: {why}");
                    failed.extend(unit.iter().map(|&i| all[i].path.clone()));
                }
            }
            progress.done.fetch_add(unit.len(), Ordering::Relaxed);
            continue;
        }
        // A Continue and what was one are never replaced by a rename (`moments::outside`), and nothing of ours lies beside them.
        if let (true, Some(exclusion)) = (outside::base_of(&storage.join(&first.path)).is_some(), &exclusion) {
            let beside: Vec<&Item> = unit[1..].iter().map(|&i| all[i]).collect();
            match put_moment_back(plan, storage, first, &beside, unit[0] < new.len(), exclusion) {
                MomentBack::There => count(&mut put, &mut replaced),
                MomentBack::Stays => kept += unit.len(),
                MomentBack::Failed(why) => {
                    eprintln!("backup: {}: {why}", first.path);
                    failed.extend(unit.iter().map(|&i| all[i].path.clone()));
                }
            }
            progress.done.fetch_add(unit.len(), Ordering::Relaxed);
            continue;
        }
        // 1. Every file of the unit copied beside its place, synced and checked.
        let mut staged: Vec<(&Item, PathBuf, PathBuf, bool, String)> = Vec::new();
        let mut left: Option<Left> = None;
        for (k, &i) in unit.iter().enumerate() {
            let item = all[i];
            let to = storage.join(&item.path);
            let tmp = to.with_file_name(if k == 0 { format!(".pocket-restore-{}", std::process::id()) } else { format!(".pocket-restore-{}-{k}", std::process::id()) });
            let is_new = i < new.len();
            // Compared as missing, and there now: a save that arrived (Syncthing) stays. On a file system without case it may
            // be this file's twin that just came back: that one is named, as this file didn't get back.
            if is_new && to.symlink_metadata().is_ok() {
                left = Some(Left::Stays { twin: back.contains(&item.path.to_lowercase()) });
                break;
            }
            if !is_new && unwritten {
                left = Some(Left::Failed);
                break;
            }
            // What a power cut left under this name (pids repeat after a start): the copy is made new.
            if tmp.symlink_metadata().is_ok() {
                let _ = std::fs::remove_file(&tmp);
            }
            // On the card before it can replace anything (`copy_file`'s sync): a power cut leaves the old save or the new one.
            match copy_file(&plan.dir.join(&item.stored), &tmp, Some(item.modified), true) {
                // The backup's file changed since the comparison (cut short over the file share): not what was compared.
                Ok((bytes, _, _)) if bytes != item.bytes => {
                    let _ = std::fs::remove_file(&tmp);
                    eprintln!("backup: {}: {bytes} bytes in the backup, {} listed", item.path, item.bytes);
                    left = Some(Left::Failed);
                }
                // The same size and other bytes (edited over the file share): not what was backed up either.
                Ok((_, _, digest)) if item.sha256.as_ref().is_some_and(|d| !d.eq_ignore_ascii_case(&digest)) => {
                    let _ = std::fs::remove_file(&tmp);
                    eprintln!("backup: {}: the backup's copy is not the one its list names (SHA-256)", item.path);
                    left = Some(Left::Failed);
                }
                Ok((_, _, digest)) => staged.push((item, to, tmp, is_new, digest)),
                Err(CopyError::Source(e)) | Err(CopyError::Target(e)) => {
                    eprintln!("backup: {}: {e}", item.path);
                    left = Some(Left::Failed);
                }
            }
            if left.is_some() {
                break;
            }
        }
        // Looked at again as late as it can be: the copy took time, and a save may have arrived during it. What goes is the
        // file that was there when the player said yes, and the one that was copied away. One that is gone makes way.
        let goes = |item: &Item, to: &Path| {
            let Ok(now) = outside::lay(to, exclusion.as_ref()) else { return false };
            let outside::Lay::File(Some(content)) = &now else { return now.is_empty() };
            let decides = psp_slot(&item.path).is_none() && !with_state(item);
            let as_copied = copied.get(item.path.as_str()).is_some_and(|sha| sha.eq_ignore_ascii_case(&content.hex()));
            as_copied && (with_state(item) || !newer_here(to, item)) && (!decides || plan.seen.get(&item.path) == Some(&now))
        };
        if left.is_none() && staged.iter().any(|(item, to, _, is_new, _)| !is_new && !goes(item, to)) {
            left = Some(Left::Stays { twin: false });
        }
        // What comes without its state is about the one in the backup. Another one may lie here, also since the comparison.
        if left.is_none() && staged.iter().any(|(item, ..)| state_of(&item.path).is_some_and(|s| !states.contains(s) && !shows_the_same(plan, storage, s))) {
            left = Some(Left::Stays { twin: false });
        }
        if let Some(left) = left {
            for (_, _, tmp, ..) in &staged {
                let _ = std::fs::remove_file(tmp);
            }
            for &i in &unit {
                match left {
                    Left::Stays { twin: false } => kept += 1,
                    Left::Stays { twin: true } | Left::Failed => failed.push(all[i].path.clone()),
                }
            }
            progress.done.fetch_add(unit.len(), Ordering::Relaxed);
            continue;
        }
        // 2. Renamed into place, then each folder synced: a folder the card can't sync for real (EIO) doesn't count.
        let mut renamed: Vec<(&Item, PathBuf, bool)> = Vec::new();
        for (item, to, tmp, is_new, digest) in staged {
            // The state didn't get there, so what belongs to it doesn't either.
            if with_state(item) && !renamed.iter().any(|(r, ..)| state_of(&item.path) == Some(r.path.as_str())) {
                let _ = std::fs::remove_file(&tmp);
                failed.push(item.path.clone());
                continue;
            }
            // A file compared as missing has no copy in Before restore: what arrived during the copy can't be replaced at all.
            // Of the others only the one that was copied away goes, looked at once more where nobody can reach it.
            let result = if is_new {
                crate::exfat_rename::rename_no_replace_fallback(&tmp, &to).map(|()| Swapped::Done)
            } else {
                crate::fsutil::swap_save(&to, &tmp, copied.get(item.path.as_str()).copied(), &digest)
            };
            match result {
                Ok(Swapped::Done) => renamed.push((item, to, is_new)),
                Ok(Swapped::Stays) => kept += 1,
                Err(e) if is_new && e.kind() == std::io::ErrorKind::AlreadyExists => {
                    let _ = std::fs::remove_file(&tmp);
                    if back.contains(&item.path.to_lowercase()) {
                        failed.push(item.path.clone());
                    } else {
                        kept += 1;
                    }
                }
                Err(e) => {
                    let _ = std::fs::remove_file(&tmp);
                    eprintln!("backup: {}: {e}", item.path);
                    swaps_open |= !is_new;
                    failed.push(item.path.clone());
                }
            }
        }
        let mut synced: std::collections::HashMap<PathBuf, bool> = std::collections::HashMap::new();
        for (item, to, is_new) in renamed {
            let dir = to.parent().unwrap_or(storage).to_path_buf();
            let ok = *synced.entry(dir.clone()).or_insert_with(|| match crate::fsutil::sync_dir_checked(&dir) {
                Ok(()) => true,
                Err(e) => {
                    eprintln!("backup: {}: {e}", dir.display());
                    false
                }
            });
            if !ok {
                failed.push(item.path.clone());
            } else if is_new {
                put += 1;
                back.insert(item.path.to_lowercase());
            } else {
                replaced += 1;
            }
        }
        progress.done.fetch_add(unit.len(), Ordering::Relaxed);
    }
    // Each file was synced before its rename; saves can lie on two file systems (the Wii's, a second card's).
    crate::fsutil::flush_all();
    // One that couldn't be brought to an end stays written down, for the next start.
    if !swaps.is_empty() && !swaps_open {
        write_swaps(&data, &[]).unwrap_or_else(|e| eprintln!("backup: {e}"));
    }
    Ok(Restored { put, replaced, kept, waiting: plan.waiting.len(), failed, stopped, before })
}

/// Whether the card's state at `state` holds what the backup's does, byte for byte. Asked under the game's lock.
fn shows_the_same(plan: &RestorePlan, storage: &Path, state: &str) -> bool {
    let Some(item) = plan.shown.get(state) else { return false };
    let held = || match &item.sha256 {
        Some(digest) => Ok(digest.clone()),
        None => outside::content_of(&plan.dir.join(&item.stored)).map(|c| c.hex()),
    };
    outside::content_of(&storage.join(state)).is_ok_and(|here| here.len() == item.bytes && held().is_ok_and(|h| h.eq_ignore_ascii_case(&here.hex())))
}

enum MomentBack {
    There,
    /// What is there now is newer, or arrived or changed meanwhile.
    Stays,
    Failed(String),
}

/// One moment of the backup back to its game, with its picture and its note (`beside`) or none of them. The Continue that lies
/// there gets a kept name, and Previous quit stays as it is.
fn put_moment_back(plan: &RestorePlan, storage: &Path, item: &Item, beside: &[&Item], is_new: bool, exclusion: &outside::Exclusion) -> MomentBack {
    let to = storage.join(&item.path);
    // The backup's file may have changed since the comparison: not what was compared, or not what was backed up.
    let read = |item: &Item| -> Result<Vec<u8>, String> {
        let (file, _) = outside::read_whole(&plan.dir.join(&item.stored)).map_err(|e| e.to_string())?;
        match file.len() as u64 == item.bytes && item.sha256.as_ref().is_none_or(|d| d.eq_ignore_ascii_case(&crate::fsutil::sha256_hex(&file))) {
            true => Ok(file),
            false => Err("the backup's copy is not the one its list names".into()),
        }
    };
    let file = match read(item) {
        Ok(file) => file,
        Err(e) => return MomentBack::Failed(e),
    };
    let png = beside.iter().find(|i| i.path.ends_with(".png"));
    let mark = match beside.iter().find(|i| i.path.ends_with(MARK)).map(|i| read(i)).transpose() {
        Ok(mark) => mark,
        Err(e) => return MomentBack::Failed(e),
    };
    let beside = outside::Beside {
        picture: png.and_then(|i| read(i).map_err(|e| eprintln!("backup: {}: {e}", i.path)).ok()),
        battery_unsaved: beside.iter().any(|i| i.path.ends_with(UNSAVED)),
    };
    let Some(seen) = plan.seen.get(&item.path) else { return MomentBack::Failed(crate::save_copy::SAVES_IN_USE.into()) };
    if !outside::lay(&to, Some(exclusion)).is_ok_and(|now| now == *seen) {
        return MomentBack::Stays;
    }
    let decided = outside::decide_holding(exclusion, &to, |_| if is_new { to.symlink_metadata().is_err() } else { !newer_here(&to, item) });
    let ticket = match decided {
        Ok(outside::Decided::Go(t)) => t,
        Ok(outside::Decided::No) => return MomentBack::Stays,
        Ok(outside::Decided::Busy) => return MomentBack::Failed(crate::save_copy::SAVES_IN_USE.into()),
        Err(e) => return MomentBack::Failed(e.to_string()),
    };
    if matches!(seen, outside::Lay::Moment(shown) if !ticket.is_as(shown)) {
        return MomentBack::Stays;
    }
    // First the mark: a cut in between leaves a Continue that is at worst set aside, never one taken for another game's.
    let is_auto = item.path.ends_with(".pstate.auto.z");
    let mark_at = storage.join(format!("{}{MARK}", item.path));
    let was = match std::fs::read(&mark_at) {
        Ok(was) => Some(was),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return MomentBack::Failed(e.to_string()),
    };
    let set_mark = |to: &Option<Vec<u8>>| match to {
        Some(bytes) => mark_at.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|()| crate::fsutil::write_atomic_checked(&mark_at, bytes)),
        None => match std::fs::remove_file(&mark_at) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
            done => done.and_then(|()| crate::fsutil::sync_dir_checked(mark_at.parent().unwrap_or(storage))),
        },
    };
    if is_auto && was != mark {
        if let Err(e) = set_mark(&mark) {
            let _ = set_mark(&was);
            return MomentBack::Failed(e.to_string());
        }
    }
    let back = match outside::bring_with(exclusion, ticket, file, Some(UNIX_EPOCH + Duration::from_secs(item.modified)), beside) {
        outside::Installed::Done => return MomentBack::There,
        outside::Installed::Late => MomentBack::Stays,
        // It may lie there: its mark stays with it.
        outside::Installed::Unconfirmed(why) => return MomentBack::Failed(why.to_string()),
        outside::Installed::Nothing(why) => MomentBack::Failed(why.to_string()),
    };
    if is_auto && was != mark {
        if let Err(e) = set_mark(&was) {
            eprintln!("backup: {}: {e}", mark_at.display());
        }
    }
    back
}

/// pocket-ui's own folder for a card at `storage`. Tests: one of their own beside the card's folders, so that none meets what
/// another one left open.
fn own_data(storage: &Path) -> PathBuf {
    if cfg!(test) { storage.join("data") } else { outside::data_dir() }
}

/// A PSP save goes in as a whole folder (`PSP/SAVEDATA/<slot>`): the game reads its files together and signs one with the
/// other. The new folder is made beside the old one, read back, and the two change places in one step where the file system
/// can, else in two. What was wanted is written down before anything moves, so a start after a power cut finds the old save or
/// the new one, whole, and never a folder that is missing or mixed.
///
/// Everything here has a `.pui-` name, which neither a backup nor Sync takes, and lies in `SAVEDATA` itself, so the folders
/// move without a copy. A list in pocket-ui's own folder says which `SAVEDATA` have something open.
pub mod psp {
    use super::*;
    use crate::fsutil::{sync_dir_checked, FlockGuard, Kept};

    /// Shared by the players for as long as they run, held alone while a folder changes.
    const LOCK: &str = "psp-saves.lock";
    /// The `SAVEDATA` folders with a note in them.
    const OPEN: &str = "psp-restores.json";
    const OURS: &str = ".pui-slot-";
    const EVERY: Duration = Duration::from_millis(50);

    /// Shown when a note can't be read: nobody knows then which of the folders is the save.
    pub const NOTE_DAMAGED: &str = "A PSP save was being put back when the power went, and the note about it is damaged. Nothing was deleted. Look into PSP/SAVEDATA on a computer.";

    /// One file of a slot, or an empty folder in it (the name ends in `/`).
    #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, serde::Serialize, serde::Deserialize)]
    pub struct Part {
        /// Within the slot.
        pub path: String,
        pub bytes: u64,
        pub sha256: String,
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
    enum Phase {
        /// The new folder is being written; the old one hasn't been touched.
        Making,
        /// The new folder is whole on the card. From here on the two may change places.
        Ready,
        /// It is decided. What lies beside the slot is no longer needed.
        Clearing,
    }

    #[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
    struct Note {
        version: u32,
        slot: String,
        phase: Phase,
        /// None: there was no such save.
        old: Option<Vec<Part>>,
        new: Vec<Part>,
    }

    /// What lies in the slot's place.
    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub enum Lies {
        New,
        Old,
        /// Something that was in neither: another program's, and never replaced.
        Other,
        Nothing,
    }

    struct Places {
        dir: PathBuf,
        note: PathBuf,
        /// Two names beside the slot: the new folder is made under the first, the old one waits under one of them.
        beside: [PathBuf; 2],
    }

    impl Places {
        fn of(dir: &Path, slot: &str) -> Places {
            let key = &crate::fsutil::sha256_hex(slot.as_bytes())[..16];
            let at = |end: &str| dir.join(format!("{OURS}{key}{end}"));
            Places { dir: dir.to_path_buf(), note: at(".json"), beside: [at(".new"), at(".old")] }
        }
    }

    /// A step that a power cut may end. Tests: or that the card refuses.
    fn step(name: &str) -> std::io::Result<()> {
        crate::fsutil::crash_point(name);
        #[cfg(test)]
        if let Some(errno) = tests::ON_STEP.with_borrow(|on| on.as_ref().and_then(|f| f(name))) {
            return Err(std::io::Error::from_raw_os_error(errno));
        }
        Ok(())
    }

    fn said(at: &Path) -> impl Fn(std::io::Error) -> String + '_ {
        move |e| format!("{}: {e}", at.display())
    }

    /// Every file of the folder at `dir`, sorted; None when nothing is there. An error for what no PSP writes (a link) and for
    /// what can't be read.
    pub fn parts_of(dir: &Path) -> std::io::Result<Option<Vec<Part>>> {
        fn walk(dir: &Path, before: &str, out: &mut Vec<Part>) -> std::io::Result<()> {
            for e in std::fs::read_dir(dir)? {
                let e = e?;
                let odd = |why: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, format!("{}: {why}", e.path().display()));
                let name = e.file_name().into_string().map_err(|_| odd(crate::fsutil::log_line("its name can't be read")))?;
                let (kind, path) = (e.file_type()?, format!("{before}{name}"));
                if kind.is_dir() {
                    let had = out.len();
                    walk(&e.path(), &format!("{path}/"), out)?;
                    if out.len() == had {
                        out.push(Part { path: format!("{path}/"), bytes: 0, sha256: String::new() });
                    }
                } else if kind.is_file() {
                    out.push(Part { bytes: e.metadata()?.len(), sha256: crate::signed_data::sha256_file(&e.path())?, path });
                } else {
                    return Err(odd("not a file"));
                }
            }
            Ok(())
        }
        match dir.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
            Ok(m) if !m.is_dir() => return Err(std::io::Error::new(std::io::ErrorKind::InvalidData, "not a folder")),
            Ok(_) => {}
        }
        let mut out = Vec::new();
        walk(dir, "", &mut out)?;
        out.sort();
        Ok(Some(out))
    }

    /// Whether every part is a file as PSP games write them. Of anything else nobody knows what it is for.
    pub(super) fn all_known(parts: &[Part]) -> bool {
        parts.iter().all(|p| !p.path.contains('/') && is_allowed_psp_save_filename(&p.path))
    }

    /// The PSP's saves for one writer alone: no PSP game of ours runs, and none starts.
    pub struct Alone(#[allow(dead_code)] FlockGuard);

    /// A PSP game's hold on the saves, for as long as it runs: no folder changes under it.
    pub struct Playing(#[allow(dead_code)] FlockGuard);

    fn lock_file(data: &Path) -> std::io::Result<std::fs::File> {
        std::fs::create_dir_all(data)?;
        std::fs::OpenOptions::new().create(true).truncate(false).read(true).write(true).open(data.join(LOCK))
    }

    /// None: a game has them.
    pub fn alone(data: &Path, wait: Duration) -> std::io::Result<Option<Alone>> {
        let until = std::time::Instant::now() + wait;
        Ok(FlockGuard::poll(lock_file(data)?, EVERY, || std::time::Instant::now() >= until)?.map(Alone))
    }

    /// The saves for a game that starts: whatever a restore left open is finished before it sees a file.
    pub fn play(data: &Path, wait: Duration) -> Result<Playing, String> {
        let until = std::time::Instant::now() + wait;
        let busy = || crate::save_copy::SAVES_IN_USE.to_string();
        loop {
            finish(data, until.saturating_duration_since(std::time::Instant::now()))?;
            let file = lock_file(data).map_err(said(data))?;
            let held = FlockGuard::poll_shared(file, EVERY, || std::time::Instant::now() >= until).map_err(said(data))?.ok_or_else(busy)?;
            // A restore that ended by force between the two leaves its note.
            if open_dirs(data)?.is_empty() {
                return Ok(Playing(held));
            }
            if std::time::Instant::now() >= until {
                return Err(busy());
            }
        }
    }

    fn listed(data: &Path) -> Result<Vec<PathBuf>, String> {
        match crate::fsutil::read_kept(&data.join(OPEN)) {
            Kept::Good(list) | Kept::Restored(list) => Ok(list),
            Kept::Missing => Ok(Vec::new()),
            Kept::Damaged => Err(NOTE_DAMAGED.into()),
            Kept::Unclear(_) => Err(format!("{}: {}", data.join(OPEN).display(), crate::fsutil::log_line("the card gives no answer"))),
        }
    }

    /// The listed folders that are there now. One on a card that isn't in keeps its place in the list and stops nobody.
    fn open_dirs(data: &Path) -> Result<Vec<PathBuf>, String> {
        Ok(listed(data)?.into_iter().filter(|d| d.is_dir()).collect())
    }

    fn write_list(data: &Path, list: &[PathBuf]) -> Result<(), String> {
        let file = data.join(OPEN);
        if list.is_empty() { remove_kept(&file).map_err(said(&file)) } else { write_kept(&file, list).map_err(said(&file)) }
    }

    /// Finishes or takes back what a restore left open. Ok(true): there was something. Err: something is still open, and no PSP
    /// game may read these saves.
    pub fn finish(data: &Path, wait: Duration) -> Result<bool, String> {
        if open_dirs(data)?.is_empty() {
            return Ok(false);
        }
        let alone = alone(data, wait).map_err(said(data))?.ok_or_else(|| crate::save_copy::SAVES_IN_USE.to_string())?;
        finish_holding(data, &alone)
    }

    pub(super) fn finish_holding(data: &Path, _alone: &Alone) -> Result<bool, String> {
        let dirs = open_dirs(data)?;
        let mut trouble = None;
        for dir in &dirs {
            match finish_dir(dir) {
                Ok(true) => {
                    let mut list = listed(data)?;
                    list.retain(|d| d != dir);
                    write_list(data, &list)?;
                }
                // Decided, and only its leftovers couldn't be cleared: the next start tries again.
                Ok(false) => {}
                Err(why) => {
                    eprintln!("backup: {}: {why}", dir.display());
                    trouble = trouble.or(Some(why));
                }
            }
        }
        trouble.map_or(Ok(!dirs.is_empty()), Err)
    }

    /// Whether no note is left in `dir`.
    fn finish_dir(dir: &Path) -> Result<bool, String> {
        let mut clear = true;
        for e in std::fs::read_dir(dir).map_err(said(dir))? {
            let name = e.map_err(said(dir))?.file_name();
            let Some(name) = name.to_str().filter(|n| n.starts_with(OURS)) else { continue };
            let at = dir.join(name);
            // A note that was never finished: whoever wrote it held the lock, so it is gone.
            if name.contains(".json.") && name.ends_with(".tmp") {
                std::fs::remove_file(&at).map_err(said(&at))?;
            }
            if !name.ends_with(".json") {
                continue;
            }
            let bytes = std::fs::read(&at).map_err(said(&at))?;
            let note = serde_json::from_slice::<Note>(&bytes).ok().filter(|n| n.version == 1 && !n.slot.is_empty() && !n.slot.contains('/'));
            let note = note.ok_or(NOTE_DAMAGED)?;
            let places = Places::of(dir, &note.slot);
            if places.note != at {
                return Err(NOTE_DAMAGED.into());
            }
            clear &= settle(note, &places)?.1;
        }
        Ok(clear)
    }

    /// The new folder at the slot's place `to`, or everything as it was. `old`: what lies there as far as the caller knows; any
    /// other content stays. `from`: the backup's folder with the files `items` of the slot in it.
    pub(super) fn put(data: &Path, _alone: &Alone, to: &Path, old: Option<&[Part]>, items: &[&Item], from: &Path) -> Result<Lies, String> {
        let (Some(dir), Some(slot)) = (to.parent(), to.file_name().and_then(|n| n.to_str())) else { return Err(crate::fsutil::log_line("no slot").into()) };
        let places = Places::of(dir, slot);
        crate::fsutil::create_dir_all_checked(dir).map_err(said(dir))?;
        let mut list = listed(data)?;
        if !list.iter().any(|d| d == dir) {
            list.push(dir.to_path_buf());
            write_list(data, &list)?;
        }
        let mut note = Note { version: 1, slot: slot.into(), phase: Phase::Making, old: old.map(<[Part]>::to_vec), new: Vec::new() };
        let made = make(&places, to, &mut note, items, from);
        if let Err(why) = &made {
            eprintln!("backup: {}: {why}", to.display());
        }
        // Whatever happened, the card says how it stands, as it would after a power cut.
        let (lies, clear) = settle(note, &places)?;
        if clear && finish_dir(dir).unwrap_or(false) {
            list.retain(|d| d != dir);
            write_list(data, &list)?;
        }
        match made {
            // There, and the card didn't confirm it.
            Err(why) if lies != Lies::New || !clear => Err(why),
            _ => Ok(lies),
        }
    }

    /// On the card when this returns, with everything else that was done in the folder: an error, also one of the folder's sync,
    /// means that a start after a power cut may find the note from before, so nothing goes on from here.
    fn write(places: &Places, note: &Note) -> Result<(), String> {
        let bytes = serde_json::to_vec(note).map_err(|e| e.to_string())?;
        crate::fsutil::write_atomic_checked(&places.note, &bytes).map_err(said(&places.note))
    }

    fn make(places: &Places, to: &Path, note: &mut Note, items: &[&Item], from: &Path) -> Result<(), String> {
        let [new, _] = &places.beside;
        step("psp-note").map_err(said(&places.note))?;
        write(places, note)?;
        step("psp-copies").map_err(said(new))?;
        std::fs::create_dir(new).map_err(said(new))?;
        for item in items {
            let name = item.path.rsplit('/').next().unwrap_or_default();
            let at = new.join(name);
            step("psp-copy").map_err(said(&at))?;
            let (bytes, _, sha256) = match copy_file(&from.join(&item.stored), &at, Some(item.modified), true) {
                Ok(got) => got,
                Err(CopyError::Source(e) | CopyError::Target(e)) => return Err(said(&at)(e)),
            };
            if bytes != item.bytes || item.sha256.as_ref().is_some_and(|d| !d.eq_ignore_ascii_case(&sha256)) {
                return Err(format!("{}: {}", item.path, crate::fsutil::log_line("the backup's copy is not the one its list names")));
            }
            note.new.push(Part { path: name.into(), bytes, sha256 });
        }
        note.new.sort();
        sync_dir_checked(new).map_err(said(new))?;
        if parts_of(new).map_err(said(new))?.as_ref() != Some(&note.new) {
            return Err(format!("{}: {}", new.display(), crate::fsutil::log_line("not what was written")));
        }
        // As late as it can be: what came since stays.
        if parts_of(to).map_err(said(to))? != note.old {
            return Ok(());
        }
        // Ready only once the card has confirmed it: on an unconfirmed note `settle` must not bring the new folder anywhere, also
        // not into an empty place.
        let ready = Note { phase: Phase::Ready, ..note.clone() };
        step("psp-ready").map_err(said(&places.note))?;
        write(places, &ready)?;
        *note = ready;
        change_places(places, to, note.old.is_some()).map_err(said(to))
    }

    fn change_places(places: &Places, to: &Path, there: bool) -> std::io::Result<()> {
        let [new, old] = &places.beside;
        if there {
            step("psp-exchange")?;
            match exchange(new, to) {
                Ok(()) => return sync_dir_checked(&places.dir),
                Err(e) if crate::exfat_rename::is_unsupported(&e) => {}
                Err(e) => return Err(e),
            }
            step("psp-park")?;
            std::fs::rename(to, old)?;
            sync_dir_checked(&places.dir)?;
        }
        step("psp-place")?;
        // Of a folder that has something in it by now rename(2) says so and leaves it alone.
        std::fs::rename(new, to)?;
        sync_dir_checked(&places.dir)
    }

    /// Both names keep a folder all the time.
    fn exchange(a: &Path, b: &Path) -> std::io::Result<()> {
        #[cfg(test)]
        if tests::NO_EXCHANGE.get() || std::env::var_os("POCKETUI_TEST_NO_EXCHANGE").is_some() {
            return Err(std::io::Error::from_raw_os_error(libc::EINVAL));
        }
        crate::exfat_rename::try_rename_exchange(a, b)
    }

    /// Brings one slot to an end from wherever it stands, by what the folders hold. True: nothing of ours is left beside it.
    fn settle(mut note: Note, places: &Places) -> Result<(Lies, bool), String> {
        let to = places.dir.join(&note.slot);
        let lies = |dir: &Path| -> Result<Lies, String> {
            Ok(match parts_of(dir).map_err(said(dir))? {
                None => Lies::Nothing,
                Some(p) if note.phase != Phase::Making && p == note.new => Lies::New,
                Some(p) if Some(&p) == note.old.as_ref() => Lies::Old,
                Some(_) => Lies::Other,
            })
        };
        let go = |from: &Path, to: &Path| -> Result<(), String> {
            step("psp-back").and_then(|()| std::fs::rename(from, to)).and_then(|()| sync_dir_checked(&places.dir)).map_err(said(to))
        };
        // Nothing moves before the note says Ready. Should the card have kept the older note all the same, the old save goes back.
        if note.phase == Phase::Making && lies(&to)? == Lies::Nothing {
            for at in &places.beside {
                if lies(at)? == Lies::Old {
                    go(at, &to)?;
                    break;
                }
            }
        }
        if note.phase == Phase::Ready {
            // Each turn brings one folder to where it belongs.
            for _ in 0..4 {
                let beside = [lies(&places.beside[0])?, lies(&places.beside[1])?];
                let at = |what: Lies| beside.iter().position(|l| *l == what).map(|i| &places.beside[i]);
                match lies(&to)? {
                    // Changed at the last moment, by somebody who had it open: what they wrote is the save.
                    Lies::New if at(Lies::Other).is_some() => match at(Lies::Nothing) {
                        Some(free) => go(&to, free)?,
                        None => break,
                    },
                    // It was empty before, so nothing beside it was ever the save. Whether the card confirmed Ready before the
                    // restore ended isn't known here, and the restore may have said that it failed: the place stays empty.
                    Lies::Nothing if note.old.is_none() => break,
                    Lies::Nothing => match at(Lies::Other).or(at(Lies::New)).or(at(Lies::Old)) {
                        Some(back) => go(back, &to)?,
                        None => break,
                    },
                    _ => break,
                }
            }
        }
        let now = lies(&to)?;
        let clear = clear(&mut note, places).map_err(|e| eprintln!("backup: {}: {e}", places.dir.display())).is_ok();
        Ok((now, clear))
    }

    /// Takes away what lies beside the slot, the note last. A folder that is neither the old nor the new one is kept under a
    /// name of its own.
    fn clear(note: &mut Note, places: &Places) -> Result<(), String> {
        if note.phase != Phase::Clearing {
            // Under the first name lies a folder that isn't whole yet while the note says Making, under the second one nothing.
            for at in places.beside.iter().skip(usize::from(note.phase == Phase::Making)) {
                let known = match parts_of(at).map_err(said(at))? {
                    None => true,
                    Some(p) => p == note.new || Some(&p) == note.old.as_ref(),
                };
                if !known {
                    let free = (1..).map(|n| at.with_extension(format!("kept-{n}"))).find(|p| p.symlink_metadata().is_err()).unwrap_or_default();
                    std::fs::rename(at, &free).map_err(said(at))?;
                    eprintln!("backup: another program changed the PSP save {} meanwhile; its files are in {}", note.slot, free.display());
                }
            }
            // From here on a folder may be half gone, and says nothing about whose it was.
            note.phase = Phase::Clearing;
            step("psp-decided").map_err(said(&places.note))?;
            write(places, note)?;
        }
        for at in &places.beside {
            step("psp-clear").map_err(said(at))?;
            match std::fs::remove_dir_all(at) {
                Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(said(at)(e)),
                _ => {}
            }
        }
        sync_dir_checked(&places.dir).map_err(said(&places.dir))?;
        step("psp-done").map_err(said(&places.note))?;
        match std::fs::remove_file(&places.note) {
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(said(&places.note)(e)),
            _ => {}
        }
        sync_dir_checked(&places.dir).map_err(said(&places.dir))
    }

    #[cfg(test)]
    mod tests {
        use super::super::tests::{put as file, WHEN};
        use super::*;
        use crate::testutil::TestDir;
        use std::os::unix::process::ExitStatusExt;

        type OnStep = Box<dyn Fn(&str) -> Option<i32>>;
        thread_local! {
            /// Runs at every step of this thread; a number is the card's answer to it.
            pub static ON_STEP: std::cell::RefCell<Option<OnStep>> = const { std::cell::RefCell::new(None) };
            /// The file system knows no exchange, as exFAT.
            pub static NO_EXCHANGE: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
        }

        const SLOT: &str = "roms/psp/PSP/SAVEDATA/ULUS10041000";
        const OLD: &[(&str, &str)] = &[("DATA.BIN", "old data"), ("PARAM.SFO", "old param"), ("ICON1.PMF", "only in the old one")];
        const NEW: &[(&str, &str)] = &[("DATA.BIN", "the new data"), ("PARAM.SFO", "new param"), ("SECURE.DAT", "only in the new one")];

        fn lay_out(storage: &Path, files: &[(&str, &str)], time: u64) {
            let _ = std::fs::remove_dir_all(storage.join(SLOT));
            for (name, text) in files {
                file(storage, &format!("{SLOT}/{name}"), text, time);
            }
        }

        /// A backup of NEW, and the older OLD on the card.
        fn card(storage: &Path, root: &Path) -> PathBuf {
            lay_out(storage, NEW, WHEN);
            let b = create(storage, root, &measure(storage, root, false).items, Reason::Manual, WHEN, "1", &Progress::default()).unwrap();
            lay_out(storage, OLD, WHEN - 3600);
            b.dir
        }

        fn made(name: &str) -> (TestDir, PathBuf, PathBuf, PathBuf) {
            let d = TestDir::new(name);
            let (storage, root) = (d.join("s"), d.join("backups"));
            let backup = card(&storage, &root);
            (d, storage, root, backup)
        }

        fn run(backup: &Path, storage: &Path, root: &Path) -> Restored {
            let plan = compare(backup, storage, root).unwrap();
            restore(&plan, storage, root, WHEN, "1", &Progress::default()).unwrap()
        }

        fn is(storage: &Path, files: &[(&str, &str)]) -> bool {
            let mut want: Vec<(String, String)> = files.iter().map(|(n, t)| (n.to_string(), t.to_string())).collect();
            want.sort();
            let read = |e: std::fs::DirEntry| (e.file_name().into_string().unwrap(), std::fs::read_to_string(e.path()).unwrap());
            let mut here: Vec<_> = std::fs::read_dir(storage.join(SLOT)).into_iter().flatten().map(|e| read(e.unwrap())).collect();
            here.sort();
            here == want
        }

        /// What lies in SAVEDATA beside the save.
        fn left(storage: &Path) -> Vec<String> {
            let dir = storage.join(SLOT);
            std::fs::read_dir(dir.parent().unwrap()).unwrap().map(|e| e.unwrap().file_name().into_string().unwrap()).filter(|n| n != "ULUS10041000").collect()
        }

        /// Restored, the save is the backup's in every file: also the one it doesn't have is gone, and in the copy of before.
        #[test]
        fn a_psp_save_comes_back_as_the_whole_folder() {
            for no_exchange in [false, true] {
                NO_EXCHANGE.set(no_exchange);
                let (_d, storage, root, backup) = made("psp-whole");
                let done = run(&backup, &storage, &root);
                assert_eq!((done.put, done.replaced, done.kept, done.failed.len()), (1, 2, 0, 0), "{done:?}");
                assert!(is(&storage, NEW) && left(&storage).is_empty(), "{:?}", left(&storage));
                let mut before: Vec<_> = done.before.unwrap().manifest.items.iter().map(|i| i.path[SLOT.len() + 1..].to_string()).collect();
                before.sort();
                assert_eq!(before, ["DATA.BIN", "ICON1.PMF", "PARAM.SFO"]);
                assert!(!own_data(&storage).join(OPEN).exists());
                NO_EXCHANGE.set(false);
            }
        }

        /// The card refuses one step after the other, on both ways: the folder is the old save or the new one each time, a
        /// result that says "back" is true, and the next start clears up and changes nothing.
        #[test]
        fn a_step_the_card_refuses_leaves_the_old_save_or_the_new_one() {
            let steps = std::rc::Rc::new(std::cell::RefCell::new(std::collections::BTreeSet::new()));
            for no_exchange in [false, true] {
                NO_EXCHANGE.set(no_exchange);
                let seen = steps.clone();
                ON_STEP.set(Some(Box::new(move |s| { seen.borrow_mut().insert(s.to_string()); None })));
                let (_d, storage, root, backup) = made("psp-steps");
                assert_eq!(run(&backup, &storage, &root).failed.len(), 0);
                let all: Vec<String> = steps.borrow().iter().cloned().collect();
                for step in all {
                    let (_d, storage, root, backup) = made("psp-step");
                    let refused = step.clone();
                    ON_STEP.set(Some(Box::new(move |s| (s == refused).then_some(libc::ENOSPC))));
                    let done = run(&backup, &storage, &root);
                    let (old, new) = (is(&storage, OLD), is(&storage, NEW));
                    assert!(old || new, "{step}, exchange {}: {:?}", !no_exchange, left(&storage));
                    assert!(done.replaced == 0 || new, "{step}: {done:?}");
                    assert!(done.failed.is_empty() == new, "{step}: {done:?}");
                    ON_STEP.set(None);
                    finish(&own_data(&storage), Duration::ZERO).unwrap();
                    assert!(is(&storage, if old { OLD } else { NEW }) && left(&storage).is_empty(), "{step}: {:?}", left(&storage));
                }
                NO_EXCHANGE.set(false);
            }
            for step in ["psp-exchange", "psp-park", "psp-place", "psp-copy", "psp-decided"] {
                assert!(steps.borrow().contains(step), "{step} was never tried");
            }
            ON_STEP.set(None);
        }

        /// The card confirms the files and not the folder they lie in (EIO), from one step on. The note that says what comes next may
        /// be the older one after a power cut, so neither folder moves on an unconfirmed one.
        #[test]
        fn nothing_moves_until_the_card_has_confirmed_the_note() {
            for no_exchange in [false, true] {
                for from in ["psp-note", "psp-copies", "psp-ready"] {
                    NO_EXCHANGE.set(no_exchange);
                    let (_d, storage, root, backup) = made("psp-unconfirmed");
                    let moved = std::rc::Rc::new(std::cell::Cell::new(false));
                    let seen = moved.clone();
                    ON_STEP.set(Some(Box::new(move |s| {
                        if s == from {
                            crate::fsutil::dir_syncs_fail(true);
                        }
                        seen.set(seen.get() || matches!(s, "psp-exchange" | "psp-park" | "psp-place" | "psp-clear"));
                        None
                    })));
                    let done = run(&backup, &storage, &root);
                    ON_STEP.set(None);
                    crate::fsutil::dir_syncs_fail(false);
                    NO_EXCHANGE.set(false);
                    assert!(!moved.get(), "{from}: a folder moved, or went, on a note that may not be there");
                    assert!(is(&storage, OLD), "{from}: {done:?}");
                    assert_eq!((done.put + done.replaced, done.failed.len()), (0, 3), "{from}: {done:?}");
                    finish(&own_data(&storage), Duration::ZERO).unwrap();
                    assert!(is(&storage, OLD) && left(&storage).is_empty(), "{from}: {:?}", left(&storage));
                }
            }
        }

        /// The card reports the folder's error a single time, to the first sync after a write, or every time. Either way the
        /// restore says that it failed, and a save's place that was empty stays empty: the note that would fill it isn't sure.
        #[test]
        fn an_empty_place_stays_empty_when_the_card_reports_the_notes_folder_once() {
            for once in [true, false] {
                for at in ["psp-note", "psp-ready"] {
                    let (_d, storage, root, backup) = made("psp-empty-place");
                    std::fs::remove_dir_all(storage.join(SLOT)).unwrap();
                    ON_STEP.set(Some(Box::new(move |s| {
                        if s == at {
                            if once { crate::fsutil::dir_sync_fails_once() } else { crate::fsutil::dir_syncs_fail(true) }
                        }
                        None
                    })));
                    let done = run(&backup, &storage, &root);
                    ON_STEP.set(None);
                    crate::fsutil::dir_syncs_fail(false);
                    assert!(done.put == 0 && !done.failed.is_empty(), "{at}, once: {once}: {done:?}");
                    assert!(!storage.join(SLOT).exists(), "{at}, once: {once}");
                    finish(&own_data(&storage), Duration::ZERO).unwrap();
                    assert!(!storage.join(SLOT).exists() && left(&storage).is_empty(), "{at}, once: {once}: {:?}", left(&storage));
                    // Without the error it goes there.
                    assert!(run(&backup, &storage, &root).failed.is_empty() && is(&storage, NEW), "{at}, once: {once}");
                }
            }
            let d = TestDir::new("psp-list-once");
            crate::fsutil::dir_sync_fails_once();
            assert!(write_list(&d, &[d.join("SAVEDATA")]).is_err(), "nor is the list on the card then");
        }

        /// The note says Ready though its folder's sync failed, and the note that takes that back can't be written either. The next
        /// start clears it away and leaves the empty place empty, as the restore said.
        #[test]
        fn a_ready_note_that_failed_fills_no_empty_place_at_the_next_start() {
            let (_d, storage, root, backup) = made("psp-ready-left");
            std::fs::remove_dir_all(storage.join(SLOT)).unwrap();
            ON_STEP.set(Some(Box::new(|s| {
                if s == "psp-ready" {
                    crate::fsutil::dir_sync_fails_once();
                }
                (s == "psp-decided").then_some(libc::EIO)
            })));
            let done = run(&backup, &storage, &root);
            ON_STEP.set(None);
            assert!(done.put == 0 && !done.failed.is_empty() && !storage.join(SLOT).exists(), "{done:?}");
            let note = std::fs::read_dir(storage.join(SLOT).parent().unwrap()).unwrap().flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "json"));
            let note: Note = serde_json::from_slice(&std::fs::read(note.expect("the note stayed")).unwrap()).unwrap();
            assert!(note.phase == Phase::Ready && note.old.is_none());
            assert!(finish(&own_data(&storage), Duration::ZERO).unwrap());
            assert!(!storage.join(SLOT).exists() && left(&storage).is_empty(), "{:?}", left(&storage));
            assert!(run(&backup, &storage, &root).failed.is_empty() && is(&storage, NEW), "without the error it goes there");
        }

        /// A card that lost the newer note all the same, with the old save parked: the start after it puts the old save back
        /// instead of clearing it away.
        #[test]
        fn a_parked_save_comes_back_when_the_card_kept_only_the_first_note() {
            NO_EXCHANGE.set(true);
            let (_d, storage, root, backup) = made("psp-parked");
            let dir = storage.join(SLOT).parent().unwrap().to_path_buf();
            let note = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
            let cut = _d.join("cut");
            let (at, first, to) = (dir.clone(), note.clone(), cut.clone());
            ON_STEP.set(Some(Box::new(move |s| {
                let files = || std::fs::read_dir(&at).unwrap().flatten().map(|e| e.path());
                match s {
                    "psp-copies" => *first.borrow_mut() = std::fs::read(files().find(|p| p.extension().is_some_and(|e| e == "json")).unwrap()).unwrap(),
                    // Parked, and the new one not in its place yet: what the card has now, with the note from before.
                    "psp-place" => {
                        for path in files() {
                            let to = to.join(path.file_name().unwrap());
                            if path.is_file() {
                                std::fs::create_dir_all(to.parent().unwrap()).unwrap();
                                std::fs::write(to, &*first.borrow()).unwrap();
                            } else {
                                std::fs::create_dir_all(&to).unwrap();
                                std::fs::read_dir(&path).unwrap().flatten().for_each(|e| _ = std::fs::copy(e.path(), to.join(e.file_name())).unwrap());
                            }
                        }
                    }
                    _ => {}
                }
                None
            })));
            assert_eq!(run(&backup, &storage, &root).failed.len(), 0);
            ON_STEP.set(None);
            NO_EXCHANGE.set(false);
            std::fs::remove_dir_all(&dir).unwrap();
            std::fs::rename(&cut, &dir).unwrap();
            assert!(!storage.join(SLOT).exists(), "cut off while the place was empty");
            write_list(&own_data(&storage), &[dir]).unwrap();
            assert!(finish(&own_data(&storage), Duration::ZERO).unwrap());
            assert!(is(&storage, OLD) && left(&storage).is_empty(), "{:?}", left(&storage));
        }

        const CUT: &str = "POCKETUI_TEST_PSP_CUT";

        /// The program dies for real, once at every step of a restore: what a game would open then is one of the two saves,
        /// whole, however often the clearing up is tried and wherever that ends.
        #[test]
        fn a_restore_that_dies_leaves_one_whole_save_for_the_next_start() {
            const NAME: &str = "backup_saves::psp::tests::a_restore_that_dies_leaves_one_whole_save_for_the_next_start";
            if let Some(dir) = std::env::var_os(CUT).map(PathBuf::from) {
                let (storage, root) = (dir.join("s"), dir.join("backups"));
                match std::env::var_os("POCKETUI_TEST_PSP_BACKUP") {
                    Some(backup) => _ = run(Path::new(&backup), &storage, &root),
                    None => _ = play(&own_data(&storage), Duration::from_secs(5)),
                }
                return;
            }
            let child = |dir: &Path, backup: Option<&Path>, at: u32, no_exchange: bool| {
                let mut c = std::process::Command::new(std::env::current_exe().unwrap());
                c.args(["--exact", NAME]).env(CUT, dir).env("POCKETUI_TEST_KILL_AT", at.to_string()).env("POCKETUI_TEST_KILL_LOG", dir.join("steps"));
                if let Some(b) = backup {
                    c.env("POCKETUI_TEST_PSP_BACKUP", b);
                }
                if no_exchange {
                    c.env("POCKETUI_TEST_NO_EXCHANGE", "1");
                }
                let end = c.output().unwrap().status;
                assert!(end.success() || end.signal() == Some(libc::SIGKILL), "{end:?}");
                !end.success()
            };
            // The first step that touches the PSP's folders: before it lies the copy of what was there.
            let (d, storage, _root, backup) = made("psp-cut-log");
            assert!(!child(&d, Some(&backup), u32::MAX, false));
            assert!(is(&storage, NEW));
            let log = std::fs::read_to_string(d.join("steps")).unwrap();
            let first = 1 + log.lines().position(|l| l.contains("psp-note")).unwrap() as u32;
            for no_exchange in [false, true] {
                std::thread::scope(|s| {
                    let tries: Vec<_> = (0..4u32)
                        .map(|lane| {
                            let child = &child;
                            s.spawn(move || {
                                let (mut old, mut new) = (0, 0);
                                for at in (first + lane..).step_by(4) {
                                    let (d, storage, _root, backup) = made("psp-cut");
                                    if !child(&d, Some(&backup), at, no_exchange) {
                                        assert!(is(&storage, NEW));
                                        return (old, new);
                                    }
                                    // The next start dies as well, and the one after it.
                                    for again in 1..=2 {
                                        child(&d, None, again + at % 3, no_exchange);
                                    }
                                    let held = play(&own_data(&storage), Duration::from_secs(5)).unwrap();
                                    let (is_old, is_new) = (is(&storage, OLD), is(&storage, NEW));
                                    assert!(is_old || is_new, "step {at}, exchange {}: {:?}", !no_exchange, left(&storage));
                                    assert!(left(&storage).is_empty(), "step {at}: {:?}", left(&storage));
                                    drop(held);
                                    if is_old { old += 1 } else { new += 1 }
                                }
                                (old, new)
                            })
                        })
                        .collect();
                    let (old, new) = tries.into_iter().map(|t| t.join().unwrap()).fold((0, 0), |a, b| (a.0 + b.0, a.1 + b.1));
                    assert!(old > 3 && new > 3, "{old} old, {new} new");
                });
            }
        }

        /// Another program's save comes at the last moment, on both ways: it stays, whole, and the backup keeps its own.
        #[test]
        fn a_save_that_comes_at_the_last_moment_is_never_replaced() {
            for (no_exchange, step) in [(false, "psp-ready"), (false, "psp-exchange"), (true, "psp-exchange"), (true, "psp-park")] {
                NO_EXCHANGE.set(no_exchange);
                let (_d, storage, root, backup) = made("psp-third");
                let theirs = [("DATA.BIN", "played meanwhile"), ("PARAM.SFO", "of that"), ("ICON1.PMF", "only in the old one")];
                let at = storage.clone();
                ON_STEP.set(Some(Box::new(move |s| {
                    if s == step {
                        for (name, text) in theirs {
                            std::fs::write(at.join(SLOT).join(name), text).unwrap();
                        }
                    }
                    None
                })));
                let done = run(&backup, &storage, &root);
                ON_STEP.set(None);
                NO_EXCHANGE.set(false);
                assert_eq!((done.put + done.replaced, done.kept), (0, 3), "{step}: {done:?}");
                assert!(is(&storage, &theirs) && left(&storage).is_empty(), "{step}: {:?}", left(&storage));
            }
        }

        /// Files in the folder that no PSP game writes: nobody knows what they are for, so the folder stays.
        #[test]
        fn a_folder_with_files_nobody_can_explain_stays() {
            for odd in ["notes.txt", "more/DATA.BIN"] {
                let (_d, storage, root, backup) = made("psp-odd");
                file(&storage, &format!("{SLOT}/{odd}"), "mine", WHEN - 7200);
                let plan = compare(&backup, &storage, &root).unwrap();
                assert!(plan.nothing_to_do() && plan.keep.len() == 3, "{odd}: {plan:?}");
                assert_eq!(restore(&plan, &storage, &root, WHEN, "1", &Progress::default()).unwrap().kept, 3);
                assert_eq!(std::fs::read_to_string(storage.join(SLOT).join("DATA.BIN")).unwrap(), "old data", "{odd}");
            }
            // One the backup doesn't have, newer than all it has: played since.
            let (_d, storage, root, backup) = made("psp-odd-newer");
            file(&storage, &format!("{SLOT}/ICON1.PMF"), "a later one", WHEN + 60);
            assert_eq!(compare(&backup, &storage, &root).unwrap().keep.len(), 3);
        }

        /// The system's Syncthing (a real process here) writes nothing between the first and the last file, and without that no
        /// file changes.
        #[test]
        #[cfg(all(target_os = "linux", feature = "brick"))]
        fn syncthing_stands_still_while_a_backup_comes_back() {
            use crate::paperplane::services::{tests::{system, Runs}, SYNCTHING};
            let (_place, tree) = system("backup");
            crate::paperplane::check_hosts_with(
                |cmd, _| { cmd.env("PAPERPLANE_ROOT", &*tree); },
                |host| {
                    if host != "paperplane" { return; }
                    let (d, storage, root, backup) = made("psp-syncthing");
                    let place = crate::paperplane::services::Place::here();
                    let system = PathBuf::from(std::env::var_os("PAPERPLANE_ROOT").unwrap());
                    let history = d.join("history");
                    let again = |now| restore_undisturbed(&compare(&backup, &storage, &root).unwrap(), &storage, &root, &history, now, "1", &Progress::default());
                    let runs = std::rc::Rc::new(Runs::start(&place, &SYNCTHING));
                    // Nothing can say that it has to stand still.
                    let (net, away) = (system.join("run/ppnet"), system.join("run/away"));
                    std::fs::rename(&net, &away).unwrap();
                    std::fs::write(&net, "no folder").unwrap();
                    assert!(again(WHEN).is_err());
                    assert!(is(&storage, OLD) && runs.writes());
                    std::fs::remove_file(&net).unwrap();
                    std::fs::rename(&away, &net).unwrap();

                    let (steps, seen, during) = (std::rc::Rc::new(std::cell::Cell::new(0)), runs.clone(), place.clone());
                    let count = steps.clone();
                    ON_STEP.set(Some(Box::new(move |_| {
                        assert!(during.stands_still(&SYNCTHING), "step {}", count.get());
                        if count.replace(count.get() + 1) == 0 { assert!(seen.still()); }
                        None
                    })));
                    let done = again(WHEN + 60).unwrap();
                    ON_STEP.set(None);
                    assert!(steps.get() > 5 && done.failed.is_empty() && is(&storage, NEW), "{done:?}");
                    assert!(runs.writes(), "it goes on afterwards");
                },
            );
        }

        /// While a PSP game runs no folder changes, and while one changes no game starts.
        #[test]
        fn a_running_game_and_a_restore_wait_for_each_other() {
            let (_d, storage, root, backup) = made("psp-lock");
            let data = own_data(&storage);
            let plan = compare(&backup, &storage, &root).unwrap();
            let (one, two) = (play(&data, Duration::ZERO).unwrap(), play(&data, Duration::ZERO).unwrap());
            let done = restore(&plan, &storage, &root, WHEN, "1", &Progress::default()).unwrap();
            assert_eq!((done.replaced + done.put, done.failed.len()), (0, 3), "{done:?}");
            assert!(is(&storage, OLD));
            drop((one, two));
            let (data2, tried) = (data.clone(), std::rc::Rc::new(std::cell::Cell::new(0)));
            let seen = tried.clone();
            ON_STEP.set(Some(Box::new(move |_| {
                seen.set(seen.get() + 1);
                assert_eq!(play(&data2, Duration::ZERO).err().as_deref(), Some(crate::save_copy::SAVES_IN_USE));
                None
            })));
            let done = restore(&plan, &storage, &root, WHEN + 60, "1", &Progress::default()).unwrap();
            ON_STEP.set(None);
            assert!(tried.get() > 5 && done.failed.is_empty() && is(&storage, NEW), "{done:?}");
            assert!(play(&data, Duration::ZERO).is_ok());
        }

        /// A note that can't be read says nothing about which folder is the save: no PSP game starts, and nothing goes. A card
        /// that isn't in stops nobody and is finished when it is back.
        #[test]
        fn a_damaged_note_stops_the_start_and_a_missing_card_does_not() {
            let (d, storage, root, backup) = made("psp-note");
            let data = own_data(&storage);
            NO_EXCHANGE.set(true);
            ON_STEP.set(Some(Box::new(|s| matches!(s, "psp-place" | "psp-back").then_some(libc::EIO))));
            assert_eq!(run(&backup, &storage, &root).failed.len(), 3);
            ON_STEP.set(None);
            NO_EXCHANGE.set(false);
            assert!(!storage.join(SLOT).exists(), "cut between the two renames");
            std::fs::rename(storage.join("roms"), d.join("out")).unwrap();
            assert!(play(&data, Duration::ZERO).is_ok(), "that card isn't in");
            std::fs::rename(d.join("out"), storage.join("roms")).unwrap();

            let note = storage.join(SLOT).with_file_name(left(&storage).into_iter().find(|n| n.ends_with(".json")).unwrap());
            let good = std::fs::read(&note).unwrap();
            for bad in [&good[..good.len() / 2], b"{}"] {
                std::fs::write(&note, bad).unwrap();
                let before = left(&storage);
                assert_eq!(play(&data, Duration::ZERO).err().as_deref(), Some(NOTE_DAMAGED));
                assert_eq!(left(&storage), before);
            }
            std::fs::write(&note, good).unwrap();
            drop(play(&data, Duration::ZERO).unwrap());
            assert!(is(&storage, NEW) && left(&storage).is_empty());
        }
    }
}

/// How old a file on the card is made, for the tests.
#[cfg(test)]
fn set_age(path: &Path, unix: u64) {
    std::fs::File::options().write(true).open(path).unwrap().set_modified(UNIX_EPOCH + Duration::from_secs(unix)).unwrap();
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    pub(super) const WHEN: u64 = 1_792_744_800;

    pub(super) fn put(root: &Path, rel: &str, text: &str, time: u64) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, text).unwrap();
        set_age(&p, time);
    }

    /// What the sample's save `rel` holds: its own path, a Continue as the card keeps one.
    fn content(rel: &str) -> Vec<u8> {
        if rel.ends_with(".pstate.auto.z") { crate::state_file::pack(rel.as_bytes()).unwrap() } else { rel.into() }
    }

    /// `/storage` as on a device with some of everything, what must go and what must never.
    fn sample(storage: &Path) {
        for rel in SAVES {
            put(storage, rel, rel, WHEN);
            std::fs::write(storage.join(rel), content(rel)).unwrap();
            set_age(&storage.join(rel), WHEN);
        }
        for rel in NOT_SAVES {
            put(storage, rel, "not a save", WHEN);
        }
    }

    const SAVES: &[&str] = &[
        "roms/gba/Game.srm",
        "roms/gb/Sub/Other Game.sav",
        "roms/gb/Pokemon.rtc",
        "roms/nds/Game.dsv",
        "roms/psx/Game.pstate",
        "roms/snes/Game.pstate.auto",
        "roms/savestates/gba/Game.state1",
        "roms/savestates/dreamcast/Game.pstate",
        "roms/savestates/dreamcast/.cores/nodosumi/Game.pstate",
        "roms/savestates/dreamcast/.cores/nodosumi/Game.pstate.png",
        "roms/savestates/dreamcast/.cores/nodosumi/Game.pstate.auto.z",
        "roms/savestates/dreamcast/.cores/nodosumi/Game.pstate.undo",
        "roms/savestates/dreamcast/.cores/nodosumi/Game.pstate.earlier1",
        "roms/savestates/gba/Game.pstate1",
        "roms/savestates/gba/Game.pstate.earlier-3",
        "roms/ps2/Mcd001.ps2",
        "roms/ps2/Mcd-Multitap1-1.ps2",
        "roms/bios/GC/MemoryCardA.USA.raw",
        "roms/bios/GC/USA/01-GZLE-save.gci",
        "roms/3ds/azahar/sdmc/Nintendo 3DS/a/b/title/00040000/0011/data/00000001.sav",
        "roms/3ds/azahar/sdmc/Nintendo 3DS/a/b/extdata/00000000/0022/x.bin",
        ".config/dolphin-emu/Wii/title/00010000/52534245/data/save.bin",
        ".config/dolphin-emu/Wii/title/00010004/52534245/data/banner.bin",
        ".local/share/scummvm/saves/monkey.s01",
        ".local/share/scummvm/saves/atlantis.012",
        // The emulators' own save places (none of these was in a backup). PSP: the memory stick, also an
        // old one beside games in a folder of their own; Dreamcast: Flycast's cards among the BIOS files; dArkOS's saves.
        "roms/psp/PSP/SAVEDATA/ULUS10041000/DATA.BIN",
        "roms/psp/PSP/SAVEDATA/ULUS10041000/PARAM.SFO",
        "roms/psp/PSP/SAVEDATA/ULUS10041000/ICON0.PNG",
        "roms/psp/PSP/SAVEDATA/ULUS10041000/SECURE.DAT",
        "roms/psp/RPG/PSP/SAVEDATA/ULES00151/DATA.BIN",
        "roms/psp/RPG/Japan/Disc 1/PSP/SAVEDATA/ULJS00001/DATA.BIN",
        "roms/bios/dc/MK-5111750_vmu_save_A1.bin",
        "roms/bios/dc/vmu_save_B2.bin",
        "roms/bios/dc/vmu/Sonic Adventure/vmu0.bin",
        "roms/bios/dc/vmu/Jet Grind Radio/vmu3.bin",
        "roms/bios/dc/vmu0.bin",
        "saves/gba/Game.srm",
        "saves/gb/Pokemon.rtc",
        "saves/psp/PSP/SAVEDATA/ULUS10041000/DATA.BIN",
    ];
    const NOT_SAVES: &[&str] = &[
        "roms/gba/Game.gba",
        "roms/ps2/Game.iso",
        "roms/ps2/sub/Mcd001.ps2",
        "roms/bios/scph5501.bin",
        "roms/bios/GC/IPL.bin",
        "roms/bios/GC/USA/IPL.bin",
        "roms/bios/GC/dsp_rom.sav",
        "roms/backup/pocket-ui/2026/settings.srm",
        "roms/backup/pocket-ui-saves/2026/files/roms/gba/Game.srm",
        "roms/sync-backups/2026/gba/Game.srm",
        "roms/.hidden/Game.srm",
        "roms/3ds/azahar/sdmc/Nintendo 3DS/a/b/title/00040000/0011/content/game.app",
        "roms/3ds/azahar/old.sav",
        "roms/3ds/Game.3ds",
        ".config/dolphin-emu/Wii/title/00000001/00000002/data/system.sav",
        ".config/dolphin-emu/Wii/title/00010000/52534245/content/game.wad",
        ".config/pocket-ui/settings.sav",
        ".local/share/scummvm/scummvm.log",
        "roms/psp/Game.iso",
        "roms/psp/PSP/GAME/Homebrew/EBOOT.PBP",
        "roms/psp/PSP/SYSTEM/ppsspp.ini",
        "roms/psp/PSP/SAVEDATA/loose.bin",
        // Parked by a player in a save's folder: archives and game images are no save (save safety 0.9, small items).
        "roms/psp/PSP/SAVEDATA/ULUS10041000/old saves.zip",
        "roms/psp/PSP/SAVEDATA/ULUS10041000/Backup.7Z",
        "roms/psp/PSP/SAVEDATA/ULUS10041000/x.rar",
        "roms/psp/RPG/PSP/SAVEDATA/ULES00151/Game.iso",
        "roms/psp/RPG/PSP/SAVEDATA/ULES00151/Game.cso",
        "saves/psp/PSP/SAVEDATA/ULUS10041000/Game.chd",
        "roms/bios/dc/dc_boot.bin",
        "roms/bios/dc/dc_flash.bin",
        "roms/bios/dc/boot.bin",
        "roms/bios/dc/flash.bin",
        "roms/bios/dc/config",
        "roms/bios/dc/shaders/abcd1234.bin",
        "roms/bios/dc/vmu/Sonic Adventure/vmu4.bin",
        "roms/bios/dc/vmu/Sonic Adventure/vmu0.bin.bak",
        "roms/bios/dc/MK-5111750_vmu_save_A1.bin.pocket-core.bak",
        "roms/bios/vmu_save_A1.bin",
        "saves/backup/pocket-ui-history/saves/gba/A-0123/1000-0.srm",
        "saves/.hidden/Game.srm",
        "saves/gba/Game.gba",
        "saves/psp/PSP/SYSTEM/ppsspp.ini",
        "saves/psp/PSP/PPSSPP_STATE/x.ini",
    ];

    #[test]
    fn saves_and_states_go_in_and_games_and_bios_files_never() {
        let d = TestDir::new("saves-walk");
        sample(&d);
        let (items, skipped) = walk(&d);
        let mut got: Vec<&str> = items.iter().map(|i| i.path.as_str()).collect();
        let mut want = SAVES.to_vec();
        got.sort();
        want.sort();
        assert_eq!(got, want);
        assert_eq!(skipped, 0);
        assert!(!wanted("../x.srm") && !wanted("roms/../../x.srm") && !wanted("/roms/x.srm") && !wanted(""));
    }

    /// The PSP's own fonts, plugins and textures are no saves, however their files end. A backup of an older version that has
    /// some is still a whole one: its saves come back and they don't.
    #[test]
    fn a_psps_system_files_are_no_saves_and_an_old_backup_with_them_is_whole() {
        let d = TestDir::new("saves-psp-nand");
        let (storage, root) = (d.join("s"), d.join("backups"));
        let system = ["roms/psp/PSP/NAND/test.srm", "roms/psp/RPG/Japan/PSP/nand/test.srm", "saves/psp/PSP/NAND/x.sav", "roms/psp/PSP/PLUGINS/a/a.sav", "saves/psp/PSP/TEXTURES/ULUS/x.srm"];
        let saves = ["roms/gba/NAND/x.srm", "roms/psp/NAND/Game.pstate", "roms/psp/PSP/SAVEDATA/ULUS10041/DATA.BIN"];
        for rel in system.iter().chain(&saves) {
            put(&storage, rel, "bytes", WHEN);
        }
        let items = measure(&storage, &root, false).items;
        assert_eq!(items.iter().map(|i| i.path.as_str()).collect::<Vec<_>>(), saves);
        let b = create(&storage, &root, &items, Reason::Manual, WHEN, "1", &Progress::default()).unwrap();
        // As an older version wrote it.
        let list = b.dir.join(MANIFEST);
        let mut manifest: serde_json::Value = serde_json::from_slice(&std::fs::read(&list).unwrap()).unwrap();
        for rel in system {
            let mut item = manifest["items"][0].clone();
            item["path"] = rel.into();
            manifest["items"].as_array_mut().unwrap().push(item);
        }
        std::fs::write(&list, serde_json::to_vec(&manifest).unwrap()).unwrap();
        let plan = compare(&b.dir, &d.join("flashed"), &root).unwrap();
        assert_eq!((plan.new.len(), plan.damaged), (saves.len(), 0), "{plan:?}");
        assert!(plan.new.iter().all(|i| saves.contains(&i.path.as_str())));
    }

    /// What real games write into their slots, by any name: Metal Gear Solid: Peace Walker's `00000000.000`, inviZimals'
    /// `GAMEDATA` without an ending. A list of known endings left them out of the backup without a word, and the save was
    /// gone after flashing. Every test had used names from that list.
    #[test]
    fn a_psp_save_comes_back_whole_however_its_game_names_the_files() {
        let d = TestDir::new("saves-psp-names");
        let (storage, root) = (d.join("s"), d.join("backups"));
        let slots: &[(&str, &[&str])] = &[
            ("roms/psp/PSP/SAVEDATA/ULUS10509GAME", &["00000000.000", "PARAM.SFO", "ICON0.PNG"]),
            ("roms/psp/PSP/SAVEDATA/UCES01241", &["GAMEDATA", "PARAM.SFO"]),
            ("saves/psp/PSP/SAVEDATA/ULES01372", &["00000000.000", "PARAM.SFO"]),
            ("roms/psp/RPG/PSP/SAVEDATA/ULUS10000", &["SAVE.S01", "monkey.key.dat", "PASSLOG", "SLOT1", "DATA00.BIN", "a.b.c", "SYSTEM.INI"]),
        ];
        let mut want = Vec::new();
        for (slot, names) in slots {
            for name in *names {
                put(&storage, &format!("{slot}/{name}"), name, WHEN);
                want.push(format!("{slot}/{name}"));
            }
            for name in ["client.p12", "payload.sh", "wifi.json", "game.ppst", "game.pstate"] {
                put(&storage, &format!("{slot}/{name}"), "no save", WHEN);
            }
        }
        want.sort();
        let items = measure(&storage, &root, false).items;
        assert_eq!(items.iter().map(|i| i.path.clone()).collect::<Vec<_>>(), want);
        let b = create(&storage, &root, &items, Reason::Manual, WHEN, "1", &Progress::default()).unwrap();
        let flashed = d.join("flashed");
        let plan = compare(&b.dir, &flashed, &root).unwrap();
        assert_eq!((plan.new.len(), plan.damaged), (want.len(), 0), "{plan:?}");
        restore(&plan, &flashed, &root, WHEN, "1", &Progress::default()).unwrap();
        for rel in &want {
            assert_eq!(std::fs::read_to_string(flashed.join(rel)).unwrap(), Path::new(rel).file_name().unwrap().to_str().unwrap());
        }
    }

    /// Secrets, scripts, logs and every kind of save state stay out of a PSP save's folder, in any case.
    #[test]
    fn secrets_scripts_and_states_in_a_psp_save_folder_are_no_save() {
        for name in [
            "client.p12", "CLIENT.P12", "cert.pem", "priv.key", "site.crt", "wifi.json", "notes.txt", "payload.sh", "x.exe", "x.so", "x.dll",
            "a.zip", "a.tar", "a.tar.gz", "id_rsa", "id_ed25519", ".hidden", "wifi.json~", "Game.pstate", "Game.pstate1", "Game.pstate.auto.z",
            "Game.pstate.png", "Game.ppst", "Game.state", "Game.state1", "Game.state.auto", "Game.state1.png", "Game.sstate", "Game.savestate", "",
        ] {
            for slot in ["roms/psp/PSP/SAVEDATA/ULUS10041", "roms/psp/RPG/PSP/SAVEDATA/ULUS10041", "saves/psp/PSP/SAVEDATA/ULUS10041"] {
                assert!(!wanted(&format!("{slot}/{name}")), "{slot}/{name}");
            }
        }
        assert!(wanted("roms/psp/Game.pstate"), "a state beside the game is one still");
    }

    /// An older, complete backup whose payload is damaged, refused, or couldn't be read when it was made: PARAM.SFO and the
    /// pictures were put back without it, or beside another save's payload. The slot stays out whole, others come back.
    #[test]
    fn a_psp_slot_the_backup_does_not_hold_whole_stays_out_whole() {
        let slot = "roms/psp/PSP/SAVEDATA/ULUS10509GAME";
        let whole = "roms/psp/PSP/SAVEDATA/UCES01241";
        type Spoil = fn(&Path, &mut Manifest);
        let spoils: [(&str, Spoil); 4] = [
            ("cut short", |dir, _| put(dir, "files/roms/psp/PSP/SAVEDATA/ULUS10509GAME/00000000.000", "cut", WHEN)),
            ("missing", |dir, _| std::fs::remove_file(dir.join("files/roms/psp/PSP/SAVEDATA/ULUS10509GAME/00000000.000")).unwrap()),
            ("refused", |_, m| m.items.iter_mut().filter(|i| i.path.ends_with(".000")).for_each(|i| i.path = i.path.replace(".000", ".exe"))),
            ("unreadable", |_, m| {
                let at = m.items.iter().position(|i| i.path.ends_with(".000")).unwrap();
                let gone = m.items.remove(at);
                m.unreadable.push(gone.path);
            }),
        ];
        for (what, spoil) in spoils {
            let d = TestDir::new("saves-psp-broken");
            let (storage, root) = (d.join("s"), d.join("backups"));
            let mut items = Vec::new();
            for (s, name) in [(slot, "00000000.000"), (slot, "PARAM.SFO"), (slot, "ICON0.PNG"), (whole, "GAMEDATA"), (whole, "PARAM.SFO")] {
                put(&storage, &format!("{s}/{name}"), "from the backup", WHEN);
                items.push(Item { path: format!("{s}/{name}"), stored: String::new(), bytes: 15, modified: WHEN, sha256: None });
            }
            let b = create(&storage, &root, &items, Reason::Manual, WHEN, "1", &Progress::default()).unwrap();
            let mut manifest = b.manifest.clone();
            spoil(&b.dir, &mut manifest);
            std::fs::write(b.dir.join(MANIFEST), serde_json::to_vec(&manifest).unwrap()).unwrap();
            // Another, older save lies on the card; its ICON0.PNG is missing.
            for name in ["00000000.000", "PARAM.SFO"] {
                put(&storage, &format!("{slot}/{name}"), "on the card", WHEN - 3600);
            }
            std::fs::remove_file(storage.join(slot).join("ICON0.PNG")).unwrap();
            std::fs::remove_dir_all(storage.join(whole)).unwrap();
            let plan = compare(&b.dir, &storage, &root).unwrap();
            assert!(plan.damaged >= 2, "{what}: said on the page: {plan:?}");
            restore(&plan, &storage, &root, WHEN, "1", &Progress::default()).unwrap();
            for name in ["00000000.000", "PARAM.SFO"] {
                assert_eq!(std::fs::read_to_string(storage.join(slot).join(name)).unwrap(), "on the card", "{what}: {name}");
            }
            assert!(!storage.join(slot).join("ICON0.PNG").exists(), "{what}");
            assert_eq!(std::fs::read_to_string(storage.join(whole).join("GAMEDATA")).unwrap(), "from the backup", "{what}");
        }
    }

    /// An archive or game image a player parked in a PSP save's folder stays out of the backup (and of Sync's and the web
    /// companion's saves), every file a game writes there goes in. Before, any file below `SAVEDATA/<game>/` counted.
    #[test]
    fn an_archive_parked_in_a_psp_save_folder_is_no_save() {
        for rel in [
            "roms/psp/PSP/SAVEDATA/ULUS10041/DATA.BIN",
            "roms/psp/PSP/SAVEDATA/ULUS10041/PARAM.SFO",
            "roms/psp/PSP/SAVEDATA/ULUS10041/ICON0.PNG",
            "roms/psp/PSP/SAVEDATA/ULUS10041/PIC1.PNG",
            "roms/psp/PSP/SAVEDATA/ULUS10041/SND0.AT3",
            "roms/psp/PSP/SAVEDATA/ULUS10041/ICON1.PMF",
            "saves/psp/PSP/SAVEDATA/ULUS10041/SECURE.BIN",
            "roms/psp/PSP/SAVEDATA/ULUS10041/SLOT0.DAT",
            "roms/psp/PSP/SAVEDATA/ULUS10041/GAME.SAV",
            "roms/psp/PSP/SAVEDATA/ULUS10041/SYSTEM.SYS",
            "roms/psp/PSP/SAVEDATA/ULUS10041/PROFILE.DATA",
        ] {
            assert!(wanted(rel), "{rel}");
        }
        for rel in [
            "roms/psp/PSP/SAVEDATA/ULUS10041/saves.zip",
            "roms/psp/PSP/SAVEDATA/ULUS10041/saves.7z",
            "roms/psp/PSP/SAVEDATA/ULUS10041/saves.RAR",
            "roms/psp/PSP/SAVEDATA/ULUS10041/Game.iso",
            "roms/psp/Sub/PSP/SAVEDATA/X/Game.cso",
            "saves/psp/PSP/SAVEDATA/X/Game.chd",
            "roms/psp/PSP/SAVEDATA/X/EBOOT.PBP",
            "roms/psp/PSP/SAVEDATA/ULUS10041/client.p12",
            "roms/psp/PSP/SAVEDATA/ULUS10041/cert.pem",
            "roms/psp/PSP/SAVEDATA/ULUS10041/priv.key",
            "roms/psp/PSP/SAVEDATA/ULUS10041/auth.json",
            "roms/psp/PSP/SAVEDATA/ULUS10041/notes.txt",
            "roms/psp/PSP/SAVEDATA/ULUS10041/run.sh",
            "roms/psp/PSP/SAVEDATA/ULUS10041/debug.log",
        ] {
            assert!(!wanted(rel), "{rel}");
        }
    }

    #[test]
    fn links_are_not_followed() {
        let d = TestDir::new("saves-links");
        put(&d, "elsewhere/Secret.srm", "x", WHEN);
        std::fs::create_dir_all(d.join("roms/gba")).unwrap();
        std::os::unix::fs::symlink(d.join("elsewhere"), d.join("roms/gba/link")).unwrap();
        std::os::unix::fs::symlink(d.join("elsewhere/Secret.srm"), d.join("roms/gba/Link.srm")).unwrap();
        assert!(walk(&d).0.is_empty());
    }

    #[test]
    fn a_plan_says_the_size_first_and_whether_it_fits() {
        let d = TestDir::new("saves-plan");
        sample(&d);
        let p = measure(&d, &d.join("roms/backup/pocket-ui-saves"), true);
        assert_eq!(p.items.len(), SAVES.len());
        assert_eq!(p.bytes, SAVES.iter().map(|s| content(s).len() as u64).sum::<u64>());
        assert!(p.needed > p.bytes && p.second_card);
        assert!(p.free.is_some());
        let mut full = p.clone();
        full.free = Some(p.needed - 1);
        assert!(!full.fits());
        full.free = Some(p.needed);
        assert!(full.fits());
    }

    #[test]
    fn a_backup_is_whole_keeps_times_and_comes_back_after_flashing() {
        let d = TestDir::new("saves-round");
        let (storage, root) = (d.join("a"), d.join("backups"));
        sample(&storage);
        let plan = measure(&storage, &root, false);
        let b = create(&storage, &root, &plan.items, Reason::Manual, WHEN, "1.2.3", &Progress::default()).unwrap();
        assert_eq!(list(&root), vec![b.clone()]);
        assert_eq!(b.bytes(), plan.bytes);
        assert_eq!(std::fs::read_to_string(b.dir.join("files/roms/gba/Game.srm")).unwrap(), "roms/gba/Game.srm");
        assert_eq!(seconds(&std::fs::metadata(b.dir.join("files/roms/gba/Game.srm")).unwrap()), WHEN);
        assert!(!std::fs::read_dir(&root).unwrap().flatten().any(|e| e.file_name().to_string_lossy().starts_with('.')));
        assert!(crate::backup::list(&root).is_empty(), "the settings page's list has no business with it");

        // A card flashed again: nothing but the backup, put back by way of a computer.
        let fresh = d.join("fresh");
        std::fs::create_dir_all(&fresh).unwrap();
        let plan = compare(&b.dir, &fresh, &root).unwrap();
        assert_eq!((plan.new.len(), plan.replace.len(), plan.keep.len(), plan.damaged), (SAVES.len(), 0, 0, 0));
        let done = restore(&plan, &fresh, &root, WHEN + 9, "1.2.3", &Progress::default()).unwrap();
        assert_eq!((done.put, done.replaced, done.kept, done.failed.len(), done.before), (SAVES.len(), 0, 0, 0, None));
        for rel in SAVES {
            assert!(std::fs::read(fresh.join(rel)).unwrap() == content(rel), "{rel}");
            assert_eq!(seconds(&std::fs::metadata(fresh.join(rel)).unwrap()), WHEN);
        }
        for rel in NOT_SAVES {
            assert!(!fresh.join(rel).exists(), "{rel}");
        }
        assert!(compare(&b.dir, &fresh, &root).unwrap().nothing_to_do(), "a second restore has nothing to do");
    }

    #[test]
    fn a_newer_save_is_never_overwritten_and_an_older_one_is_kept_in_a_backup() {
        let d = TestDir::new("saves-newer");
        let (storage, root) = (d.join("s"), d.join("backups"));
        for rel in ["roms/gba/Newer.srm", "roms/gba/Older.srm", "roms/gba/Same.srm", "roms/gba/Touched.srm", "roms/gba/Clash.srm", "roms/gba/Gone.srm"] {
            put(&storage, rel, "from the backup", WHEN);
        }
        let plan = measure(&storage, &root, false);
        let b = create(&storage, &root, &plan.items, Reason::Manual, WHEN, "1", &Progress::default()).unwrap();
        put(&storage, "roms/gba/Newer.srm", "played on", WHEN + 500);
        put(&storage, "roms/gba/Older.srm", "older one", WHEN - 500);
        put(&storage, "roms/gba/Touched.srm", "from the backup", WHEN + 500); // Same bytes, other time.
        put(&storage, "roms/gba/Clash.srm", "other bytes at the same time", WHEN + 1);
        std::fs::remove_file(storage.join("roms/gba/Gone.srm")).unwrap();

        let plan = compare(&b.dir, &storage, &root).unwrap();
        assert_eq!(plan.new.iter().map(|i| i.path.as_str()).collect::<Vec<_>>(), ["roms/gba/Gone.srm"]);
        assert_eq!(plan.replace.iter().map(|i| i.path.as_str()).collect::<Vec<_>>(), ["roms/gba/Older.srm"]);
        assert_eq!(plan.keep, ["roms/gba/Clash.srm", "roms/gba/Newer.srm"]);
        assert_eq!(plan.same, 2);

        let done = restore(&plan, &storage, &root, WHEN + 900, "1", &Progress::default()).unwrap();
        assert_eq!((done.put, done.replaced, done.kept), (1, 1, 2));
        let read = |rel: &str| std::fs::read_to_string(storage.join(rel)).unwrap();
        assert_eq!(read("roms/gba/Newer.srm"), "played on");
        assert_eq!(read("roms/gba/Clash.srm"), "other bytes at the same time");
        assert_eq!(read("roms/gba/Older.srm"), "from the backup");
        assert_eq!(read("roms/gba/Gone.srm"), "from the backup");
        // Both versions are still there: the kept one's in the backup, the replaced one in a backup made for it.
        assert_eq!(std::fs::read_to_string(b.dir.join("files/roms/gba/Newer.srm")).unwrap(), "from the backup");
        let before = done.before.unwrap();
        assert_eq!(before.manifest.reason, Reason::BeforeRestore);
        assert_eq!(std::fs::read_to_string(before.dir.join("files/roms/gba/Older.srm")).unwrap(), "older one");
        assert_eq!(before.manifest.items.len(), 1);
        assert_eq!(list(&root).len(), 2);
    }

    #[test]
    fn a_changed_backup_writes_nothing_outside_and_damage_is_counted() {
        let d = TestDir::new("saves-hostile");
        let (storage, root) = (d.join("s"), d.join("backups"));
        put(&storage, "roms/gba/Game.srm", "save", WHEN);
        put(&storage, "roms/gba/Two.srm", "save", WHEN);
        let plan = measure(&storage, &root, false);
        let b = create(&storage, &root, &plan.items, Reason::Manual, WHEN, "1", &Progress::default()).unwrap();
        let mut m = b.manifest.clone();
        let item = |path: &str, stored: &str| Item { path: path.into(), stored: stored.into(), bytes: 4, modified: WHEN, sha256: None };
        put(&b.dir, "files/x.bin", "evil", WHEN);
        m.items.push(item("../../evil.srm", "files/x.bin"));
        m.items.push(item("roms/gba/Game.gba", "files/x.bin"));
        m.items.push(item(".config/pocket-ui/settings.json", "files/x.bin"));
        m.items.push(item("roms/gba/Stolen.srm", "../../../secret"));
        std::fs::write(b.dir.join(MANIFEST), serde_json::to_vec(&m).unwrap()).unwrap();
        std::fs::remove_file(b.dir.join("files/roms/gba/Two.srm")).unwrap();
        let fresh = d.join("fresh");
        std::fs::create_dir_all(&fresh).unwrap();
        let plan = compare(&b.dir, &fresh, &root).unwrap();
        assert_eq!(plan.damaged, 5, "four from the edited list, one file gone");
        assert_eq!(plan.new.iter().map(|i| i.path.as_str()).collect::<Vec<_>>(), ["roms/gba/Game.srm"]);
        std::fs::write(b.dir.join(MANIFEST), "not json").unwrap();
        assert!(compare(&b.dir, &fresh, &root).is_err());
        assert!(list(&root).is_empty());
    }

    #[test]
    fn names_a_small_file_system_refuses_get_another_one_and_stay_apart() {
        let mut used = HashSet::new();
        assert_eq!(stored_name("roms/gba/Plain Name.srm", &mut used), "files/roms/gba/Plain Name.srm");
        assert_eq!(stored_name("roms/gba/Zelda: Oot?.srm", &mut used), "files/roms/gba/Zelda_ Oot_.srm");
        assert_eq!(stored_name("roms/gba/Zelda_ Oot_.srm", &mut used), "files/roms/gba/Zelda_ Oot_.srm~2");
        assert_eq!(stored_name("roms/gba/ZELDA_ OOT_.SRM", &mut used), "files/roms/gba/ZELDA_ OOT_.SRM~3");
        assert_eq!(stored_name("roms/odd. /x.sav", &mut used), "files/roms/odd/x.sav");
    }

    #[test]
    fn a_file_that_cant_be_read_is_named_and_the_rest_is_saved() {
        let d = TestDir::new("saves-unreadable");
        let (storage, root) = (d.join("s"), d.join("backups"));
        put(&storage, "roms/gba/Good.srm", "good", WHEN);
        let mut items = measure(&storage, &root, false).items;
        items.insert(0, Item { path: "roms/gba/Bad.srm".into(), stored: String::new(), bytes: 4, modified: WHEN, sha256: None });
        let b = create(&storage, &root, &items, Reason::Manual, WHEN, "1", &Progress::default()).unwrap();
        assert_eq!(b.manifest.unreadable, ["roms/gba/Bad.srm"]);
        assert_eq!(b.manifest.items.len(), 1);
    }

    #[test]
    fn a_place_that_cant_be_written_leaves_nothing_behind_and_stopping_too() {
        let d = TestDir::new("saves-nowrite");
        let storage = d.join("s");
        put(&storage, "roms/gba/Game.srm", "save", WHEN);
        let root = d.join("backups");
        let items = measure(&storage, &root, false).items;
        let stop = Progress::default();
        stop.cancel.store(true, Ordering::Relaxed);
        assert!(create(&storage, &root, &items, Reason::Manual, WHEN, "1", &stop).is_err());
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0, "stopped: nothing left");
        // What a power cut left goes with the next one.
        std::fs::create_dir_all(root.join(format!("{MAKING}1/files"))).unwrap();
        create(&storage, &root, &items, Reason::Manual, WHEN, "1", &Progress::default()).unwrap();
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 1);
        // The folder is a file: nothing can go there.
        let file = d.join("file");
        std::fs::write(&file, "x").unwrap();
        assert!(create(&storage, &file.join("backups"), &items, Reason::Manual, WHEN, "1", &Progress::default()).is_err());
    }

    #[test]
    fn a_file_that_appeared_since_the_comparison_is_not_overwritten() {
        let d = TestDir::new("saves-appeared");
        let (storage, root) = (d.join("s"), d.join("backups"));
        put(&storage, "roms/gba/A.srm", "backup", WHEN);
        let plan = measure(&storage, &root, false);
        let b = create(&storage, &root, &plan.items, Reason::Manual, WHEN, "1", &Progress::default()).unwrap();
        let fresh = d.join("fresh");
        std::fs::create_dir_all(&fresh).unwrap();
        let plan = compare(&b.dir, &fresh, &root).unwrap();
        put(&fresh, "roms/gba/A.srm", "new", WHEN + 9);
        let done = restore(&plan, &fresh, &root, WHEN, "1", &Progress::default()).unwrap();
        assert_eq!((done.put, done.kept, done.failed.len()), (0, 1, 0));
        assert_eq!(std::fs::read_to_string(fresh.join("roms/gba/A.srm")).unwrap(), "new");
    }

    /// A save arrives while the backup's copy of a file compared as missing is on its way: it stays, for real, with a large
    /// file so the copy takes time. The arrival can miss the window on a loaded machine, so it tries again; a restore that
    /// overwrites fails the content check whichever way the race went.
    #[test]
    fn a_save_that_arrives_during_the_copy_of_a_missing_file_stays() {
        let d = TestDir::new("saves-race");
        for attempt in 0..5 {
            let (backup, storage, root) = (d.join(format!("{attempt}/b")), d.join(format!("{attempt}/s")), d.join(format!("{attempt}/r")));
            let item = Item { path: "roms/gba/A.srm".into(), stored: "files/A.srm".into(), bytes: 64 << 20, modified: 1000, sha256: None };
            std::fs::create_dir_all(backup.join("files")).unwrap();
            std::fs::write(backup.join("files/A.srm"), vec![b'B'; 64 << 20]).unwrap();
            set_age(&backup.join("files/A.srm"), 1000);
            let manifest = Manifest { version: 1, created: 1000, reason: Reason::Manual, app: "1".into(), items: vec![item], unreadable: Vec::new(), unsorted: None };
            std::fs::write(backup.join(MANIFEST), serde_json::to_vec(&manifest).unwrap()).unwrap();
            std::fs::create_dir_all(&storage).unwrap();
            let plan = compare(&backup, &storage, &root).unwrap();
            assert_eq!(plan.new.len(), 1);
            let (s, r) = (storage.clone(), root.clone());
            let worker = std::thread::spawn(move || restore(&plan, &s, &r, 2000, "1", &Progress::default()).unwrap());
            let target = storage.join("roms/gba/A.srm");
            let tmp = target.with_file_name(format!(".pocket-restore-{}", std::process::id()));
            while !tmp.exists() && !worker.is_finished() {
                std::thread::yield_now();
            }
            put(&storage, "roms/gba/A.srm", "NEW PROGRESS", 3000);
            let done = worker.join().unwrap();
            assert_eq!(std::fs::read_to_string(&target).unwrap(), "NEW PROGRESS", "{done:?}");
            assert!(!tmp.exists(), "nothing left behind");
            if done.kept == 1 {
                assert_eq!((done.put, done.replaced, done.failed.len(), done.before.is_none()), (0, 0, 0, true), "{done:?}");
                return;
            }
        }
        panic!("the arrival never landed during the copy");
    }

    /// The commit itself, whichever way it is done: what is there stays, and the file on its way stays too until it is dealt with.
    #[test]
    fn the_commit_of_a_new_file_cannot_replace_anything() {
        let d = TestDir::new("saves-commit");
        std::fs::create_dir_all(&*d).unwrap();
        let (a, b, c) = (d.join("a"), d.join("b"), d.join("c"));
        std::fs::write(&a, "backup").unwrap();
        std::fs::write(&b, "arrived").unwrap();
        let e = crate::exfat_rename::rename_no_replace_fallback(&a, &b).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!((std::fs::read_to_string(&a).unwrap().as_str(), std::fs::read_to_string(&b).unwrap().as_str()), ("backup", "arrived"));
        crate::exfat_rename::rename_no_replace_fallback(&a, &c).unwrap();
        assert!(!a.exists());
        assert_eq!(std::fs::read_to_string(&c).unwrap(), "backup");
    }

    /// Syncthing brings newer progress while the confirmation is open: the older backup doesn't replace it.
    #[test]
    fn a_save_that_got_newer_after_the_comparison_is_kept() {
        let d = TestDir::new("saves-late");
        let (storage, root) = (d.join("s"), d.join("backups"));
        put(&storage, "roms/gba/A.srm", "backup", WHEN);
        let items = measure(&storage, &root, false).items;
        let b = create(&storage, &root, &items, Reason::Manual, WHEN, "1", &Progress::default()).unwrap();
        put(&storage, "roms/gba/A.srm", "old", WHEN - 3600);
        let plan = compare(&b.dir, &storage, &root).unwrap();
        assert_eq!(plan.replace.len(), 1, "older at the comparison");
        put(&storage, "roms/gba/A.srm", "from the other handheld", WHEN + 3600);
        let done = restore(&plan, &storage, &root, WHEN, "1", &Progress::default()).unwrap();
        assert_eq!((done.replaced, done.kept), (0, 1));
        assert_eq!(std::fs::read_to_string(storage.join("roms/gba/A.srm")).unwrap(), "from the other handheld");
        assert!(done.before.is_none(), "nothing was replaced, so nothing is put aside");
        assert!(done.failed.is_empty());
    }

    /// A newer save caught only at the last look, after the copy of the backup's file: `newer_here` is that look.
    #[test]
    fn the_last_look_keeps_what_is_newer_or_a_folder_and_lets_a_gone_file_come_back() {
        let d = TestDir::new("saves-look");
        let item = Item { path: "A.srm".into(), bytes: 1, modified: WHEN, stored: "A.srm".into(), sha256: None };
        put(&d, "A.srm", "x", WHEN + 60);
        assert!(newer_here(&d.join("A.srm"), &item));
        put(&d, "A.srm", "x", WHEN - 60);
        assert!(!newer_here(&d.join("A.srm"), &item));
        assert!(!newer_here(&d.join("gone.srm"), &item));
        std::fs::create_dir_all(d.join("dir")).unwrap();
        assert!(newer_here(&d.join("dir"), &item));
    }

    /// After an update from a version whose `.stignore` lacks `/backup`: told before the first copy; the player's own stays.
    #[test]
    fn the_first_backup_after_an_update_stays_off_the_sync_peers() {
        let d = TestDir::new("saves-ignore");
        let (storage, root) = (d.join("s"), d.join("backups"));
        put(&storage, "roms/gba/A.srm", "a", WHEN);
        let ignore = storage.join("roms/.stignore");
        std::fs::write(&ignore, "// Written by pocket-ui\n!**/*.srm\n*\n").unwrap();
        let items = measure(&storage, &root, false).items;
        create(&storage, &root, &items, Reason::Manual, WHEN, "1", &Progress::default()).unwrap();
        assert!(std::fs::read_to_string(&ignore).unwrap().lines().any(|l| l == "(?i)/backup"));
        std::fs::write(&ignore, "mine\n").unwrap();
        create(&storage, &root, &items, Reason::Manual, WHEN + 1, "1", &Progress::default()).unwrap();
        assert_eq!(std::fs::read_to_string(&ignore).unwrap(), "mine\n");

        // An existing `Backup` folder (e.g. FAT32 casing) must never be picked up by `wanted()` or `on_card()`.
        put(&storage, "roms/Backup/pocket-ui-history/saves/gba/A-0123456789abcdef0123456789abcdef/1000-0.srm", "old", WHEN);
        assert!(!wanted("roms/Backup/pocket-ui-history/saves/gba/A-0123456789abcdef0123456789abcdef/1000-0.srm"));
        let (card, _) = on_card(&storage);
        assert!(card.iter().all(|i| !i.path.to_ascii_lowercase().contains("pocket-ui-history")), "{card:?}");
    }

    #[test]
    fn stopping_a_restore_says_so_and_the_finished_files_stay() {
        let d = TestDir::new("saves-stop");
        let (storage, root) = (d.join("s"), d.join("backups"));
        put(&storage, "roms/gba/A.srm", "a", WHEN);
        let plan = measure(&storage, &root, false);
        let b = create(&storage, &root, &plan.items, Reason::Manual, WHEN, "1", &Progress::default()).unwrap();
        let fresh = d.join("fresh");
        std::fs::create_dir_all(&fresh).unwrap();
        let plan = compare(&b.dir, &fresh, &root).unwrap();
        let stop = Progress::default();
        stop.cancel.store(true, Ordering::Relaxed);
        let done = restore(&plan, &fresh, &root, WHEN, "1", &stop).unwrap();
        assert!(done.stopped && done.put == 0);
    }

    #[test]
    fn its_folder_is_counted_with_the_backups_but_never_on_the_clean_up_list() {
        assert_eq!(Path::new(ROOT).parent(), Path::new(crate::backup::ROOT).parent());
        assert_ne!(ROOT, crate::backup::ROOT);
        assert_ne!(MANIFEST, crate::backup::MANIFEST);
    }

    /// How long the steps take on a real card, with a card's worth of game names to walk past. `BACKUP_SAVES_TIMED` is an
    /// empty folder that may be written.
    #[test]
    #[ignore]
    fn timed_on_a_sample_tree() {
        let base = PathBuf::from(std::env::var("BACKUP_SAVES_TIMED").unwrap());
        let (storage, root) = (base.join("s"), base.join("b"));
        for system in 0..40 {
            let dir = storage.join(format!("roms/system{system}"));
            std::fs::create_dir_all(&dir).unwrap();
            for game in 0..500 {
                std::fs::write(dir.join(format!("Game {game}.rom")), "").unwrap();
            }
            for save in 0..10 {
                std::fs::write(dir.join(format!("Game {save}.srm")), vec![7u8; 1 << 20]).unwrap();
            }
        }
        let t = std::time::Instant::now();
        let plan = measure(&storage, &root, false);
        println!("{} files, {} MB: counted among 20000 names in {:?}", plan.items.len(), plan.bytes >> 20, t.elapsed());
        let t = std::time::Instant::now();
        let b = create(&storage, &root, &plan.items, Reason::Manual, WHEN, "1", &Progress::default()).unwrap();
        println!("backed up in {:?}", t.elapsed());
        let fresh = base.join("fresh");
        std::fs::create_dir_all(&fresh).unwrap();
        let t = std::time::Instant::now();
        let plan = compare(&b.dir, &fresh, &root).unwrap();
        println!("compared in {:?}", t.elapsed());
        let t = std::time::Instant::now();
        let done = restore(&plan, &fresh, &root, WHEN, "1", &Progress::default()).unwrap();
        println!("restored {} in {:?}", done.put, t.elapsed());
        assert_eq!(done.put, 400);
    }

    /// The same on a real exFAT file system. `BACKUP_SAVES_EXFAT` is a mounted one; see docs/SYSTEM-PAGES.md, "Backup & reset".
    #[test]
    #[ignore]
    fn on_exfat() {
        let d = TestDir::new("saves-exfat");
        let exfat = PathBuf::from(std::env::var("BACKUP_SAVES_EXFAT").unwrap());
        let (storage, root) = (d.join("s"), exfat.join("roms/backup/pocket-ui-saves"));
        put(&storage, "roms/gba/Zelda: Oot?.srm", "colon", WHEN);
        put(&storage, "roms/gba/Plain.srm", "plain", WHEN);
        put(&storage, "roms/gba/PLAIN.srm", "case apart", WHEN);
        let plan = measure(&storage, &root, true);
        assert!(plan.fits());
        let b = create(&storage, &root, &plan.items, Reason::Manual, WHEN, "1", &Progress::default()).unwrap();
        assert_eq!(b.manifest.items.len(), 3, "{:?}", b.manifest);
        // Saves on the same card as the backup, as with a games card. A name exFAT refuses, and the second of two names it
        // takes for one, come back named; the first of the two is not overwritten by the second.
        let on_card = exfat.join("card");
        let plan = compare(&b.dir, &on_card, &root).unwrap();
        assert_eq!(plan.new.len(), 3);
        let done = restore(&plan, &on_card, &root, WHEN, "1", &Progress::default()).unwrap();
        assert_eq!(done.failed, ["roms/gba/Plain.srm", "roms/gba/Zelda: Oot?.srm"], "{done:?}");
        assert_eq!(done.put, 1, "{done:?}");
        assert_eq!(std::fs::read_to_string(on_card.join("roms/gba/PLAIN.srm")).unwrap(), "case apart");
        // Times survive within the rule.
        let t = seconds(&std::fs::metadata(on_card.join("roms/gba/PLAIN.srm")).unwrap());
        assert!(t.abs_diff(WHEN) <= SAME_TIME, "{t}");
        let again = compare(&b.dir, &on_card, &root).unwrap();
        assert_eq!(again.same, 1, "{again:?}");
        assert!(again.replace.is_empty(), "{again:?}");
    }

    /// A backup whose copy the card couldn't write back (EIO from the file system's sync) is no backup: none is listed and
    /// the page says it failed. Before, the sync's answer was dropped and the folder published as whole;
    /// no test made a sync fail.
    #[test]
    fn a_backup_the_card_could_not_write_back_is_not_published() {
        let d = TestDir::new("saves-sync-eio");
        let (storage, root) = (d.join("s"), d.join("backups"));
        put(&storage, "roms/gba/A.srm", "save", WHEN);
        let items = measure(&storage, &root, false).items;
        syncs_fail_under(Some(&root));
        let made = create(&storage, &root, &items, Reason::Manual, WHEN, "1", &Progress::default());
        syncs_fail_under(None);
        assert!(made.is_err(), "{made:?}");
        assert!(list(&root).is_empty());
        assert_eq!(std::fs::read_dir(&root).map_or(0, |r| r.count()), 0, "nothing left behind");
    }

    /// A restore's copy that the card can't write back never replaces the save: the save stays as it was, the file is named,
    /// and no temporary file is left beside it. Before, the copy went in unsynced and was renamed over the save.
    #[test]
    fn a_restored_copy_that_could_not_be_synced_never_replaces_the_save() {
        let d = TestDir::new("saves-sync-restore");
        let (storage, root) = (d.join("s"), d.join("backups"));
        put(&storage, "roms/gba/A.srm", "from the backup", WHEN);
        let items = measure(&storage, &root, false).items;
        let b = create(&storage, &root, &items, Reason::Manual, WHEN, "1", &Progress::default()).unwrap();
        put(&storage, "roms/gba/A.srm", "older", WHEN - 3600);
        let plan = compare(&b.dir, &storage, &root).unwrap();
        assert_eq!(plan.replace.len(), 1);
        syncs_fail_under(Some(&storage.join("roms")));
        let done = restore(&plan, &storage, &root, WHEN, "1", &Progress::default());
        syncs_fail_under(None);
        let done = done.unwrap();
        assert_eq!((done.replaced, done.failed.as_slice()), (0, &["roms/gba/A.srm".to_string()][..]), "{done:?}");
        assert_eq!(std::fs::read_to_string(storage.join("roms/gba/A.srm")).unwrap(), "older");
        let left: Vec<_> = std::fs::read_dir(storage.join("roms/gba")).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, ["A.srm"], "no temporary file left");
    }

    /// A backup's file that changed after the comparison (cut short over the file share) is not put back: the save on the
    /// card stays, a missing one stays missing, and the file is named. Before, the restore took whatever the copy read;
    /// the tests only changed files before the comparison.
    #[test]
    fn a_backup_file_cut_short_after_the_comparison_is_not_put_back() {
        let d = TestDir::new("saves-cut-short");
        let (storage, root) = (d.join("s"), d.join("backups"));
        put(&storage, "roms/gba/Old.srm", "the backup's whole save", WHEN);
        put(&storage, "roms/gba/Gone.srm", "the backup's whole save", WHEN);
        let items = measure(&storage, &root, false).items;
        let b = create(&storage, &root, &items, Reason::Manual, WHEN, "1", &Progress::default()).unwrap();
        put(&storage, "roms/gba/Old.srm", "older", WHEN - 3600);
        std::fs::remove_file(storage.join("roms/gba/Gone.srm")).unwrap();
        let plan = compare(&b.dir, &storage, &root).unwrap();
        assert_eq!((plan.new.len(), plan.replace.len()), (1, 1));
        for rel in ["files/roms/gba/Old.srm", "files/roms/gba/Gone.srm"] {
            put(&b.dir, rel, "cut", WHEN);
        }
        let done = restore(&plan, &storage, &root, WHEN, "1", &Progress::default()).unwrap();
        assert_eq!((done.put, done.replaced), (0, 0), "{done:?}");
        assert_eq!(done.failed, ["roms/gba/Gone.srm", "roms/gba/Old.srm"]);
        assert_eq!(std::fs::read_to_string(storage.join("roms/gba/Old.srm")).unwrap(), "older");
        assert!(!storage.join("roms/gba/Gone.srm").exists());
        let left: Vec<_> = std::fs::read_dir(storage.join("roms/gba")).unwrap().flatten().map(|e| e.file_name()).collect();
        assert_eq!(left, ["Old.srm"], "no temporary file left");
    }

    /// A change that keeps a file's size shows only in its bytes: a save written again with the same size is compared by
    /// the list's digest (one read of the card's file), and a backup file edited to the same size after the comparison is
    /// not put back (that part red on the old code: the list held sizes and times only and the restore took it).
    #[test]
    fn a_change_that_keeps_the_size_is_seen_by_the_lists_digest() {
        let d = TestDir::new("saves-digest");
        let (storage, root) = (d.join("s"), d.join("backups"));
        put(&storage, "roms/gba/Again.srm", "AAAA", WHEN);
        put(&storage, "roms/gba/Old.srm", "BBBB", WHEN);
        put(&storage, "roms/gba/Gone.srm", "CCCC", WHEN);
        let items = measure(&storage, &root, false).items;
        let b = create(&storage, &root, &items, Reason::Manual, WHEN, "1", &Progress::default()).unwrap();
        assert!(b.manifest.items.iter().all(|i| i.sha256.as_ref().is_some_and(|h| h.len() == 64)), "{:?}", b.manifest);
        put(&storage, "roms/gba/Again.srm", "aaaa", WHEN + 60);
        put(&storage, "roms/gba/Old.srm", "bbbb", WHEN - 3600);
        std::fs::remove_file(storage.join("roms/gba/Gone.srm")).unwrap();
        let plan = compare(&b.dir, &storage, &root).unwrap();
        assert_eq!((plan.same, plan.keep.as_slice()), (0, ["roms/gba/Again.srm".to_string()].as_slice()), "{plan:?}");
        assert_eq!((plan.new.len(), plan.replace.len()), (1, 1));
        for rel in ["files/roms/gba/Old.srm", "files/roms/gba/Gone.srm"] {
            put(&b.dir, rel, "XXXX", WHEN);
        }
        let done = restore(&plan, &storage, &root, WHEN, "1", &Progress::default()).unwrap();
        assert_eq!((done.put, done.replaced), (0, 0), "{done:?}");
        assert_eq!(done.failed, ["roms/gba/Gone.srm", "roms/gba/Old.srm"]);
        assert_eq!(std::fs::read_to_string(storage.join("roms/gba/Old.srm")).unwrap(), "bbbb");
        assert!(!storage.join("roms/gba/Gone.srm").exists());
    }

    /// A backup made before the list had digests is compared and put back by size and time, as before.
    #[test]
    fn a_list_without_digests_still_compares_and_restores() {
        let d = TestDir::new("saves-no-digest");
        let (storage, root) = (d.join("s"), d.join("backups"));
        put(&storage, "roms/gba/Same.srm", "same", WHEN);
        put(&storage, "roms/gba/Gone.srm", "gone", WHEN);
        let items = measure(&storage, &root, false).items;
        let b = create(&storage, &root, &items, Reason::Manual, WHEN, "1", &Progress::default()).unwrap();
        let mut old: serde_json::Value = serde_json::from_slice(&std::fs::read(b.dir.join(MANIFEST)).unwrap()).unwrap();
        for item in old["items"].as_array_mut().unwrap() {
            assert!(item.as_object_mut().unwrap().remove("sha256").is_some());
        }
        std::fs::write(b.dir.join(MANIFEST), serde_json::to_vec(&old).unwrap()).unwrap();
        assert!(list(&root)[0].manifest.items.iter().all(|i| i.sha256.is_none()));
        std::fs::remove_file(storage.join("roms/gba/Gone.srm")).unwrap();
        let plan = compare(&b.dir, &storage, &root).unwrap();
        assert_eq!((plan.same, plan.new.len(), plan.damaged), (1, 1, 0), "{plan:?}");
        let done = restore(&plan, &storage, &root, WHEN, "1", &Progress::default()).unwrap();
        assert_eq!((done.put, done.failed.len()), (1, 0), "{done:?}");
        assert_eq!(std::fs::read_to_string(storage.join("roms/gba/Gone.srm")).unwrap(), "gone");
    }

    /// dArkOS shows its PSP memory stick twice: read only in `roms/psp/ppsspp` and writable in `saves/psp` (a hard link
    /// stands for the bind mount). The backup takes each save once, under the writable name, so a restore can put it back.
    /// Before, both went in and the restore named the read-only one as failed (review on the first fix).
    #[test]
    fn a_save_seen_in_two_places_is_backed_up_once_under_the_writable_one() {
        let d = TestDir::new("saves-alias");
        let slot = "PSP/SAVEDATA/ULUS10041000/DATA.BIN";
        put(&d, &format!("saves/psp/{slot}"), "psp", WHEN);
        std::fs::create_dir_all(d.join("roms/psp/ppsspp/PSP/SAVEDATA/ULUS10041000")).unwrap();
        std::fs::hard_link(d.join(format!("saves/psp/{slot}")), d.join(format!("roms/psp/ppsspp/{slot}"))).unwrap();
        put(&d, "roms/gba/Game.srm", "gba", WHEN);
        let got: Vec<String> = walk(&d).0.into_iter().map(|i| i.path).collect();
        assert_eq!(got, ["roms/gba/Game.srm".to_string(), format!("saves/psp/{slot}")]);
    }

    /// A PSP save is a slot folder whose files the game reads together: when one of them can't be put back (cut short in the
    /// backup after the comparison), none is, so the card never holds a new `DATA.BIN` with an old `PARAM.SFO`. Before, the
    /// files went one by one (review on the first fix).
    #[test]
    fn a_psp_save_is_restored_whole_or_not_at_all() {
        let d = TestDir::new("saves-psp-slot");
        let (storage, root) = (d.join("s"), d.join("backups"));
        let slot = "roms/psp/PSP/SAVEDATA/ULUS10041000";
        put(&storage, &format!("{slot}/DATA.BIN"), "backup data", WHEN);
        put(&storage, &format!("{slot}/PARAM.SFO"), "backup param", WHEN);
        put(&storage, &format!("{slot}/ICON0.PNG"), "backup icon", WHEN);
        let items = measure(&storage, &root, false).items;
        let b = create(&storage, &root, &items, Reason::Manual, WHEN, "1", &Progress::default()).unwrap();
        for name in ["DATA.BIN", "PARAM.SFO", "ICON0.PNG"] {
            put(&storage, &format!("{slot}/{name}"), "older", WHEN - 3600);
        }
        let plan = compare(&b.dir, &storage, &root).unwrap();
        assert_eq!(plan.replace.len(), 3);
        put(&b.dir, &format!("files/{slot}/PARAM.SFO"), "cut", WHEN);
        let done = restore(&plan, &storage, &root, WHEN, "1", &Progress::default()).unwrap();
        assert_eq!(done.replaced, 0, "{done:?}");
        assert_eq!(done.failed.len(), 3, "{done:?}");
        for name in ["DATA.BIN", "PARAM.SFO", "ICON0.PNG"] {
            assert_eq!(std::fs::read_to_string(storage.join(format!("{slot}/{name}"))).unwrap(), "older", "{name}");
        }
        assert_eq!(std::fs::read_dir(storage.join(slot)).unwrap().count(), 3, "no temporary file left");
        // Whole, it comes back whole.
        put(&b.dir, &format!("files/{slot}/PARAM.SFO"), "backup param", WHEN);
        let plan = compare(&b.dir, &storage, &root).unwrap();
        let done = restore(&plan, &storage, &root, WHEN, "1", &Progress::default()).unwrap();
        assert_eq!((done.replaced, done.failed.len()), (3, 0), "{done:?}");
        assert_eq!(std::fs::read_to_string(storage.join(format!("{slot}/PARAM.SFO"))).unwrap(), "backup param");
    }

    /// A PSP save slot with one file newer on the card (PARAM.SFO) and one older (DATA.BIN) stays as it is: the comparison
    /// keeps the whole slot, and so does a restore that finds one file got newer after the comparison. Before, the older
    /// DATA.BIN was replaced beside the newer PARAM.SFO, a mix the game never wrote.
    /// A PSP slot's DATA.BIN changed on the card with the same size and time as the backup's, its PARAM.SFO gone: the time
    /// alone took DATA.BIN for "the same", and the restore put the backup's PARAM.SFO beside a payload it doesn't belong
    /// to. Now a slot's files are compared by their bytes: DATA.BIN differs, so the slot stays as it is.
    #[test]
    fn a_psp_slot_file_with_the_backups_time_but_other_bytes_keeps_the_slot_whole() {
        let d = TestDir::new("saves-psp-same-time");
        let (storage, root) = (d.join("s"), d.join("backups"));
        let slot = "roms/psp/PSP/SAVEDATA/ULUS10041000";
        put(&storage, &format!("{slot}/DATA.BIN"), "backup data", WHEN);
        put(&storage, &format!("{slot}/PARAM.SFO"), "backup param", WHEN);
        let items = measure(&storage, &root, false).items;
        let b = create(&storage, &root, &items, Reason::Manual, WHEN, "1", &Progress::default()).unwrap();
        put(&storage, &format!("{slot}/DATA.BIN"), "other bytes", WHEN);
        std::fs::remove_file(storage.join(format!("{slot}/PARAM.SFO"))).unwrap();
        let plan = compare(&b.dir, &storage, &root).unwrap();
        assert_eq!(plan.same, 0, "{plan:?}");
        restore(&plan, &storage, &root, WHEN, "1", &Progress::default()).unwrap();
        assert_eq!(std::fs::read_to_string(storage.join(format!("{slot}/DATA.BIN"))).unwrap(), "other bytes");
        assert!(!storage.join(format!("{slot}/PARAM.SFO")).exists(), "the backup's PARAM.SFO beside another DATA.BIN");
    }

    #[test]
    fn a_psp_save_slot_with_a_newer_file_on_the_card_stays_whole() {
        let d = TestDir::new("saves-psp-newer");
        let (storage, root) = (d.join("s"), d.join("backups"));
        let slot = "roms/psp/PSP/SAVEDATA/ULUS10041000";
        put(&storage, &format!("{slot}/DATA.BIN"), "backup data", WHEN);
        put(&storage, &format!("{slot}/PARAM.SFO"), "backup param", WHEN);
        put(&storage, "roms/gba/A.srm", "backup", WHEN);
        let items = measure(&storage, &root, false).items;
        let b = create(&storage, &root, &items, Reason::Manual, WHEN, "1", &Progress::default()).unwrap();
        put(&storage, &format!("{slot}/DATA.BIN"), "older data", WHEN - 3600);
        put(&storage, &format!("{slot}/PARAM.SFO"), "newer param", WHEN + 3600);
        put(&storage, "roms/gba/A.srm", "older", WHEN - 3600);
        let plan = compare(&b.dir, &storage, &root).unwrap();
        assert_eq!(plan.replace.iter().map(|i| i.path.as_str()).collect::<Vec<_>>(), ["roms/gba/A.srm"]);
        let mut keep = plan.keep.clone();
        keep.sort();
        assert_eq!(keep, [format!("{slot}/DATA.BIN"), format!("{slot}/PARAM.SFO")]);
        let done = restore(&plan, &storage, &root, WHEN, "1", &Progress::default()).unwrap();
        assert_eq!((done.replaced, done.kept, done.failed.len()), (1, 2, 0), "{done:?}");
        assert_eq!(std::fs::read_to_string(storage.join(format!("{slot}/DATA.BIN"))).unwrap(), "older data");

        // Both older at the comparison, PARAM.SFO newer by the time of the restore: the slot stays whole too.
        put(&storage, &format!("{slot}/PARAM.SFO"), "older param", WHEN - 3600);
        let plan = compare(&b.dir, &storage, &root).unwrap();
        assert_eq!(plan.replace.len(), 2, "{plan:?}");
        put(&storage, &format!("{slot}/PARAM.SFO"), "newer param", WHEN + 3600);
        let done = restore(&plan, &storage, &root, WHEN, "1", &Progress::default()).unwrap();
        assert_eq!((done.replaced, done.kept), (0, 2), "{done:?}");
        assert_eq!(std::fs::read_to_string(storage.join(format!("{slot}/DATA.BIN"))).unwrap(), "older data");
    }

    /// A folder's sync fails for real (EIO), from the start of a restore or only once the save is in its place: that save is named
    /// as failed, not counted as put back. A missing one doesn't wait for the list of what is replaced.
    #[test]
    fn a_restored_file_whose_folder_could_not_be_synced_is_not_counted() {
        let d = TestDir::new("saves-dir-sync");
        let (storage, root) = (d.join("s"), d.join("backups"));
        put(&storage, "roms/gba/A.srm", "from the backup", WHEN);
        let items = measure(&storage, &root, false).items;
        let b = create(&storage, &root, &items, Reason::Manual, WHEN, "1", &Progress::default()).unwrap();
        for step in ["", "save-written-beside", "save-set-aside", "save-put-in-place"] {
            put(&storage, "roms/gba/A.srm", "older", WHEN - 3600);
            let plan = compare(&b.dir, &storage, &root).unwrap();
            crate::fsutil::dir_syncs_fail(step.is_empty());
            crate::fsutil::on_save_step(&storage.join("roms/gba/A.srm"), move |s| if s == step { crate::fsutil::dir_syncs_fail(true) });
            let done = restore(&plan, &storage, &root, WHEN, "1", &Progress::default());
            crate::fsutil::dir_syncs_fail(false);
            crate::fsutil::on_save_step(&storage.join("roms/gba/A.srm"), |_| {});
            let done = done.unwrap();
            assert_eq!((done.replaced, done.failed.as_slice()), (0, &["roms/gba/A.srm".to_string()][..]), "{step}: {done:?}");
            finish_swaps(&own_data(&storage)).unwrap();
            let now = std::fs::read_to_string(storage.join("roms/gba/A.srm")).unwrap();
            assert!(now == "older" || now == "from the backup", "{step}: {now}");
        }
        // The list can't be written.
        put(&storage, "roms/gba/A.srm", "older", WHEN - 3600);
        put(&storage, "roms/gba/B.srm", "missing later", WHEN);
        let b = create(&storage, &root, &measure(&storage, &root, false).items, Reason::Manual, WHEN + 60, "1", &Progress::default()).unwrap();
        put(&storage, "roms/gba/A.srm", "oldest", WHEN - 7200);
        std::fs::remove_file(storage.join("roms/gba/B.srm")).unwrap();
        let plan = compare(&b.dir, &storage, &root).unwrap();
        crate::fsutil::card_refuses(&own_data(&storage), libc::ENOSPC);
        let done = restore(&plan, &storage, &root, WHEN, "1", &Progress::default());
        crate::fsutil::card_works_again(&own_data(&storage));
        let done = done.unwrap();
        assert_eq!((done.put, done.replaced, done.failed.as_slice()), (1, 0, &["roms/gba/A.srm".to_string()][..]), "{done:?}");
        assert_eq!(std::fs::read_to_string(storage.join("roms/gba/A.srm")).unwrap(), "oldest");
    }

    #[test]
    fn scummvm_saves_go_in_with_any_ending_and_nothing_beside_them() {
        for name in ["monkey.s01", "atlantis.012", "no-ending"] {
            assert!(wanted(&format!(".local/share/scummvm/saves/{name}")), "{name}");
        }
        assert!(!wanted(".local/share/scummvm/saves") && !wanted(".local/share/scummvm/savesx/monkey.s01") && !wanted(".local/share/scummvm/monkey.s01"));
    }

    /// A Continue put back goes through every promise of a writer from outside (`moments::tests::from_outside`).
    #[test]
    fn a_continue_put_back_keeps_what_every_writer_from_outside_promises() {
        use crate::moments::tests::from_outside::{check, Route, Source};
        const REL: &str = "roms/savestates/gba/Game.pstate.auto.z";
        check("backup", &|set, file| {
            let d = TestDir::in_memory("saves-moment");
            let (storage, root) = (d.join("s"), d.join("backups"));
            put(&storage, REL, "", WHEN);
            std::fs::write(storage.join(REL), file).unwrap();
            set_age(&storage.join(REL), WHEN);
            let b = create(&storage, &root, &measure(&storage, &root, false).items, Reason::Manual, WHEN, "1", &Progress::default()).unwrap();
            std::fs::remove_file(storage.join(REL)).unwrap();
            let base = storage.join("roms/savestates/gba/Game");
            set(&base);
            let plan = compare(&b.dir, &storage, &root).unwrap();
            assert_eq!(plan.new.len() + plan.replace.len(), 1);
            let from = b.dir.join("files").join(REL);
            Route {
                keep: Box::new(d),
                base,
                data: outside::data_dir(),
                rotates: false,
                source: Source::File(Box::new(move |p| p == from)),
                run: Box::new(move || {
                    let done = restore(&plan, &storage, &root, WHEN + 60, "1", &Progress::default()).unwrap();
                    done.put + done.replaced == 1 && done.failed.is_empty()
                }),
            }
        });
    }

    /// A backup has neither a game's private files nor the mark, and one that has them puts none back.
    #[test]
    fn private_names_never_leave() {
        let d = TestDir::new("saves-private");
        let (storage, root) = (d.join("s"), d.join("backups"));
        let dir = "roms/savestates/gba";
        put(&storage, &format!("{dir}/Game.pstate1"), "slot", WHEN);
        for name in ["Game.pstate.auto.z.held", ".pui-0123456789abcdef-1.new", ".pui-empty/notes.txt", ".pui-empty/a/b.srm"] {
            put(&storage, &format!("{dir}/{name}"), "private", WHEN);
        }
        let mut items = measure(&storage, &root, false).items;
        assert_eq!(items.iter().map(|i| i.path.as_str()).collect::<Vec<_>>(), [format!("{dir}/Game.pstate1")]);
        items[0].path = format!("{dir}/Game.pstate.auto.z.held");
        let b = create(&storage, &root, &items, Reason::Manual, WHEN, "1", &Progress::default()).unwrap();
        let fresh = d.join("fresh");
        std::fs::create_dir_all(&fresh).unwrap();
        let plan = compare(&b.dir, &fresh, &root).unwrap();
        restore(&plan, &fresh, &root, WHEN, "1", &Progress::default()).unwrap();
        assert!(!fresh.join(dir).join("Game.pstate.auto.z.held").exists());
    }

    const AUTO: &str = "roms/savestates/gba/Game.pstate.auto.z";

    fn moment(text: &str) -> Vec<u8> {
        crate::state_file::pack(text.as_bytes()).unwrap()
    }

    fn put_bytes(root: &Path, rel: &str, bytes: &[u8], time: u64) {
        put(root, rel, "", time);
        std::fs::write(root.join(rel), bytes).unwrap();
        set_age(&root.join(rel), time);
    }

    /// A backup of `files` and a card where each of them is older.
    fn older_card(name: &str, files: &[(&str, &[u8])]) -> (TestDir, PathBuf, PathBuf, SavesBackup) {
        let d = TestDir::new(name);
        let (storage, root) = (d.join("s"), d.join("backups"));
        for (rel, bytes) in files {
            put_bytes(&storage, rel, bytes, WHEN);
        }
        let items = measure(&storage, &root, false).items;
        assert_eq!(items.len(), files.len());
        let b = create(&storage, &root, &items, Reason::Manual, WHEN, "1", &Progress::default()).unwrap();
        for (rel, bytes) in files {
            let old = if rel.contains(".auto.z") && !rel.ends_with(".png") { moment("old") } else { bytes.to_ascii_uppercase() };
            put_bytes(&storage, rel, &old, WHEN - 500);
        }
        (d, storage, root, b)
    }

    #[test]
    fn a_restore_waits_for_each_games_lock() {
        for (rel, bytes) in [("roms/gba/Game.srm", b"battery".to_vec()), ("saves/gba/Game.srm", b"battery".to_vec()), ("roms/savestates/gba/Game.pstate1", b"slot".to_vec()), (AUTO, moment("new"))] {
            let (_d, storage, root, b) = older_card("saves-lock", &[(rel, &bytes)]);
            let plan = compare(&b.dir, &storage, &root).unwrap();
            let mut now = WHEN;
            crate::moments::tests::locks::waits(rel, &outside::data_dir(), &storage.join("roms/savestates/gba/Game"), &[&storage], &mut || {
                now += 60;
                let done = restore(&plan, &storage, &root, now, "1", &Progress::default()).unwrap();
                assert_eq!(done.replaced + done.failed.len(), 1, "{rel}: {done:?}");
                done.replaced == 1
            });
            assert_eq!(std::fs::read(storage.join(rel)).unwrap(), bytes, "{rel}");
        }
    }

    /// The yes counts for what the comparison found. Anything written since, as old and as long as before, stays, also when it
    /// is only the Previous quit beside the Continue.
    #[test]
    fn a_restore_replaces_what_was_compared_and_nothing_else() {
        let prev = format!("{AUTO}.prev");
        for (rel, changes) in [("roms/gba/Game.srm", "roms/gba/Game.srm"), (AUTO, AUTO), (AUTO, prev.as_str())] {
            let bytes = if rel == AUTO { moment("new") } else { b"battery".to_vec() };
            let (_d, storage, root, b) = older_card("saves-drift", &[(rel, &bytes)]);
            put_bytes(&storage, changes, &moment("aaaa"), WHEN - 500);
            let plan = compare(&b.dir, &storage, &root).unwrap();
            assert_eq!(plan.replace.len(), 1);
            put_bytes(&storage, changes, &moment("bbbb"), WHEN - 500);
            let before = crate::moments::tests::locks::all(&[&storage]);
            let done = restore(&plan, &storage, &root, WHEN + 60, "1", &Progress::default()).unwrap();
            assert_eq!((done.put, done.replaced, done.kept, done.failed.len()), (0, 0, 1, 0), "{changes}: {done:?}");
            assert!(crate::moments::tests::locks::all(&[&storage]) == before, "{changes}");
            let done = restore(&compare(&b.dir, &storage, &root).unwrap(), &storage, &root, WHEN + 90, "1", &Progress::default()).unwrap();
            assert_eq!(done.replaced, 1, "{changes}: compared again");
        }
    }

    /// A sync brings a save while a restore is in the middle of replacing the one it compared: at every step it stays, whole, and
    /// so does nothing that hides it. The save that was there is in the copy from before.
    #[test]
    fn a_save_that_arrives_while_another_is_replaced_stays() {
        for rel in ["roms/gba/Game.srm", "roms/savestates/gba/Game.pstate1", "roms/ps2/Mcd001.ps2"] {
            for step in ["save-written-beside", "save-set-aside", "save-checked"] {
                let at = format!("{rel} at {step}");
                let (_d, storage, root, b) = older_card("saves-replaced", &[(rel, b"from the backup")]);
                let plan = compare(&b.dir, &storage, &root).unwrap();
                assert_eq!(plan.replace.len(), 1, "{at}");
                let to = storage.join(rel);
                let arrives = to.clone();
                crate::fsutil::on_save_step(&to, move |s| {
                    if s == step {
                        std::fs::write(&arrives, b"ARRIVED").unwrap();
                    }
                });
                let done = restore(&plan, &storage, &root, WHEN + 60, "1", &Progress::default()).unwrap();
                assert_eq!(std::fs::read(&to).unwrap(), b"ARRIVED", "{at}: {done:?}");
                assert_eq!((done.replaced, done.kept, done.failed.len()), (0, 1, 0), "{at}: {done:?}");
                let names: Vec<_> = std::fs::read_dir(to.parent().unwrap()).unwrap().flatten().map(|e| e.file_name()).filter(|n| !outside::stays_here(n)).collect();
                assert_eq!(names, [to.file_name().unwrap()], "{at}: nothing else is left");
                assert_eq!(std::fs::read(done.before.unwrap().dir.join("files").join(rel)).unwrap(), b"FROM THE BACKUP", "{at}");
                assert!(!own_data(&storage).join(SWAPS).exists(), "{at}");
            }
        }
    }

    /// The restore ends at any step of replacing a save. Whatever was in the save's place is found again before the next start
    /// reads it: the old one or the new one, whole, for an emulator's own card as for a game's save.
    #[test]
    fn a_replaced_save_is_whole_again_after_a_cut_at_any_step() {
        for rel in ["roms/gba/Game.srm", "roms/ps2/Mcd001.ps2"] {
            for step in ["save-written-beside", "save-set-aside", "save-checked", "save-put-in-place", "save-synced"] {
                let at = format!("{rel} at {step}");
                let (_d, storage, root, b) = older_card("saves-cut", &[(rel, b"from the backup")]);
                let plan = compare(&b.dir, &storage, &root).unwrap();
                let to = storage.join(rel);
                crate::fsutil::on_save_step(&to, move |s| assert!(s != step, "the power goes"));
                let run = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| restore(&plan, &storage, &root, WHEN + 60, "1", &Progress::default())));
                assert!(run.is_err(), "{at}");
                crate::fsutil::on_save_step(&to, |_| {});
                assert_eq!(finish_swaps(&own_data(&storage)), Ok(true), "{at}");
                let now = std::fs::read(&to).unwrap();
                assert!(now == b"from the backup" || now == b"FROM THE BACKUP", "{at}: {now:?}");
                let names: Vec<_> = std::fs::read_dir(to.parent().unwrap()).unwrap().flatten().map(|e| e.file_name()).filter(|n| !outside::stays_here(n)).collect();
                assert_eq!(names, [to.file_name().unwrap()], "{at}");
                assert_eq!(finish_swaps(&own_data(&storage)), Ok(false), "{at}: once");
            }
        }
    }

    /// What a game kept beside somebody else's save (`fsutil::SaveConflict`) is in a backup like the save, and comes back.
    #[test]
    fn the_copies_beside_a_save_are_backed_up_and_come_back() {
        let d = TestDir::new("saves-copies");
        let (storage, root) = (d.join("s"), d.join("backups"));
        let copies = ["roms/gba/Game.srm.conflict", "roms/gba/Game.srm.conflict-2", "roms/gb/Pets.rtc.conflict", "saves/gba/Game.sav.conflict"];
        put(&storage, "roms/gba/Game.srm", "the save", WHEN);
        for rel in copies {
            put(&storage, rel, rel, WHEN);
        }
        for other in ["roms/gba/Game.txt.conflict", "roms/gba/Game.srm.conflicts", "roms/gba/.Game.srm.save-next-0011-2233", "roms/gba/.Game.srm.save-theirs"] {
            put(&storage, other, "no save", WHEN);
        }
        let b = create(&storage, &root, &measure(&storage, &root, false).items, Reason::Manual, WHEN, "1", &Progress::default()).unwrap();
        let mut held: Vec<_> = b.manifest.items.iter().map(|i| i.path.as_str()).collect();
        held.sort();
        let mut want = copies.to_vec();
        want.push("roms/gba/Game.srm");
        want.sort();
        assert_eq!(held, want);
        std::fs::remove_dir_all(storage.join("roms")).unwrap();
        std::fs::remove_dir_all(storage.join("saves")).unwrap();
        // One of them is another copy by now, and newer.
        put(&storage, copies[0], "a later one", WHEN + 500);
        let done = restore(&compare(&b.dir, &storage, &root).unwrap(), &storage, &root, WHEN + 600, "1", &Progress::default()).unwrap();
        assert_eq!((done.put, done.kept, done.failed.len()), (4, 1, 0), "{done:?}");
        assert_eq!(std::fs::read_to_string(storage.join(copies[0])).unwrap(), "a later one");
        for rel in &copies[1..] {
            assert_eq!(std::fs::read_to_string(storage.join(rel)).unwrap(), *rel);
        }
        // They go with the save's game, so its lock covers them.
        assert_eq!(game_of(&storage, copies[1]), game_of(&storage, "roms/gba/Game.srm"));
    }

    /// The backup has a Continue whose exit couldn't write its battery save, and the save from before it. The card has gone on: a
    /// newer save stays, and so it is the game's at the next start, whatever the Continue holds. Only over the very save that the
    /// note was written about does the Continue go on.
    #[test]
    fn a_restored_continue_never_wins_over_a_save_the_card_kept() {
        const SAVE: &str = "roms/gb/Game.srm";
        const STATE: &str = "roms/savestates/gb/Game.pstate.auto.z";
        let note = format!("{STATE}.battery-unsaved");
        let _globals = crate::libretro::core_test_globals();
        let text = |t: &str| { let mut b = t.as_bytes().to_vec(); b.resize(64, 0); b };
        let state = |t: &str| { let mut b = text(t); b.resize(80, 0); crate::state_file::pack(&b).unwrap() };
        // What the card has: its save and when it was written, the backup's Continue already there or not, and what plays then.
        for (what, save, there, plays) in [
            ("a newer save", Some(("SAVE-C", WHEN + 100)), false, "SAVE-C"),
            ("a newer save, and the Continue without its note", Some(("SAVE-C", WHEN + 100)), true, "SAVE-C"),
            ("the same save", Some(("SAVE-A", WHEN)), false, "SAVE-B"),
            ("the same save, written again", Some(("SAVE-A", WHEN + 100)), false, "SAVE-B"),
            ("an older save", Some(("SAVE-0", WHEN - 900)), false, "SAVE-B"),
            ("no save", None, false, "SAVE-B"),
        ] {
            let d = TestDir::new("saves-note");
            let (storage, root) = (d.join("s"), d.join("backups"));
            put_bytes(&storage, SAVE, &text("SAVE-A"), WHEN);
            put_bytes(&storage, STATE, &state("SAVE-B"), WHEN + 200);
            put_bytes(&storage, &note, b"", WHEN + 200);
            let b = create(&storage, &root, &measure(&storage, &root, false).items, Reason::Manual, WHEN, "1", &Progress::default()).unwrap();
            assert_eq!(b.manifest.items.len(), 3);
            std::fs::remove_dir_all(storage.join("roms")).unwrap();
            if let Some((held, time)) = save {
                put_bytes(&storage, SAVE, &text(held), time);
            }
            if there {
                put_bytes(&storage, STATE, &state("SAVE-B"), WHEN + 200);
            }
            let done = restore(&compare(&b.dir, &storage, &root).unwrap(), &storage, &root, WHEN + 600, "1", &Progress::default()).unwrap();
            assert!(done.failed.is_empty(), "{what}: {done:?}");
            assert_eq!(storage.join(&note).exists(), plays == "SAVE-B", "{what}: {done:?}");
            put(&storage, "roms/gb/Game.gb", "rom", WHEN);
            let so = crate::libretro::build_stub_core(&d, "stub_libretro.so", &[]);
            let mut core = crate::libretro::Core::load(&so, &storage.join("roms/gb/Game.gb"), &d, &storage.join("roms/gb"), &[]).unwrap();
            crate::libretro::resume_at(&mut core, &storage.join(STATE));
            core.write_sram().unwrap();
            drop(core);
            assert_eq!(std::fs::read(storage.join(SAVE)).unwrap(), text(plays), "{what}: {done:?}");
        }
        // Neither a save of the game that the backup knows nothing of.
        let d = TestDir::new("saves-note-alone");
        let (storage, root) = (d.join("s"), d.join("backups"));
        put_bytes(&storage, STATE, &state("SAVE-B"), WHEN + 200);
        put_bytes(&storage, &note, b"", WHEN + 200);
        let b = create(&storage, &root, &measure(&storage, &root, false).items, Reason::Manual, WHEN, "1", &Progress::default()).unwrap();
        for (save, comes) in [("roms/gb/Other.srm", true), ("roms/gba/Game.srm", true), ("roms/gb/Game.sav", false), ("saves/gb/Game.srm", false)] {
            let fresh = d.join(save.replace('/', "-"));
            put(&fresh, save, "somebody's", WHEN - 900);
            restore(&compare(&b.dir, &fresh, &root).unwrap(), &fresh, &root, WHEN + 600, "1", &Progress::default()).unwrap();
            assert_eq!((fresh.join(STATE).exists(), fresh.join(&note).exists()), (true, comes), "{save}");
        }
    }

    /// A core that keeps its moments apart (`.cores/armgba/`) plays with the console's one battery save. A restored Continue of
    /// it goes without its note over any other save than the backup's.
    #[test]
    fn a_continue_kept_apart_never_wins_over_the_save_all_cores_share() {
        const SAVE: &str = "roms/gba/Game.srm";
        let _globals = crate::libretro::core_test_globals();
        let text = |t: &str| { let mut b = t.as_bytes().to_vec(); b.resize(64, 0); b };
        let state = |t: &str| { let mut b = text(t); b.resize(80, 0); crate::state_file::pack(&b).unwrap() };
        for core in [crate::armgba::CORE, crate::armgba::GBA_DS_CORE] {
            let auto = format!("roms/savestates/gba/.cores/{core}/Game.pstate.auto.z");
            let note = format!("{auto}.battery-unsaved");
            for (what, save, plays) in [("a newer save", Some(("SAVE-C", WHEN + 100)), "SAVE-C"), ("the same save", Some(("SAVE-A", WHEN)), "SAVE-B"), ("no save", None, "SAVE-B")] {
                let d = TestDir::new("saves-note-apart");
                let (storage, root) = (d.join("s"), d.join("backups"));
                put_bytes(&storage, SAVE, &text("SAVE-A"), WHEN);
                put_bytes(&storage, &auto, &state("SAVE-B"), WHEN + 200);
                put_bytes(&storage, &note, b"", WHEN + 200);
                let b = create(&storage, &root, &measure(&storage, &root, false).items, Reason::Manual, WHEN, "1", &Progress::default()).unwrap();
                assert_eq!(b.manifest.items.len(), 3);
                std::fs::remove_dir_all(storage.join("roms")).unwrap();
                if let Some((held, time)) = save {
                    put_bytes(&storage, SAVE, &text(held), time);
                }
                let done = restore(&compare(&b.dir, &storage, &root).unwrap(), &storage, &root, WHEN + 600, "1", &Progress::default()).unwrap();
                assert!(done.failed.is_empty() && storage.join(&auto).exists(), "{core}, {what}: {done:?}");
                assert_eq!(storage.join(&note).exists(), plays == "SAVE-B", "{core}, {what}: {done:?}");
                put(&storage, "roms/gba/Game.gba", "rom", WHEN);
                let so = crate::libretro::build_stub_core(&d, "stub_libretro.so", &[]);
                let mut playing = crate::libretro::Core::load(&so, &storage.join("roms/gba/Game.gba"), &d, &storage.join("roms/gba"), &[]).unwrap();
                crate::libretro::resume_at(&mut playing, &storage.join(&auto));
                playing.write_sram().unwrap();
                drop(playing);
                assert_eq!(std::fs::read(storage.join(SAVE)).unwrap(), text(plays), "{core}, {what}: {done:?}");
            }
        }
    }

    /// A card that ignores case takes `Game.PSTATE.AUTO.Z` for the Continue. So the list's name is the Continue here too: the one
    /// that lies there gets a kept name instead of being replaced.
    #[test]
    fn another_spelling_of_a_continue_is_still_one() {
        let (_d, storage, root, b) = older_card("saves-alias", &[(AUTO, &moment("new"))]);
        put_bytes(&storage, &format!("{AUTO}.prev"), &moment("before"), WHEN - 900);
        let mut manifest = b.manifest.clone();
        manifest.items[0].path = "roms/savestates/gba/Game.PSTATE.AUTO.Z".into();
        std::fs::write(b.dir.join(MANIFEST), serde_json::to_vec(&manifest).unwrap()).unwrap();
        let plan = compare(&b.dir, &storage, &root).unwrap();
        assert_eq!((plan.new.len(), plan.replace.len()), (0, 1), "it is the one that is there");
        restore(&plan, &storage, &root, WHEN + 60, "1", &Progress::default()).unwrap();
        let states = storage.join("roms/savestates/gba");
        let bytes: std::collections::BTreeMap<String, Vec<u8>> = std::fs::read_dir(&states).unwrap().flatten().map(|e| (e.file_name().into_string().unwrap(), std::fs::read(e.path()).unwrap())).collect();
        assert_eq!(bytes["Game.pstate.auto.z"], moment("new"));
        assert_eq!(bytes["Game.pstate.auto.z.prev"], moment("before"));
        assert!(bytes.iter().any(|(name, b)| name.contains(".kept") && *b == moment("old")), "{:?}", bytes.keys());
        assert!(!bytes.contains_key("Game.PSTATE.AUTO.Z"));
        for private in ["roms/savestates/gba/.PUI-empty/a.srm", "roms/savestates/gba/Game.PSTATE.AUTO.Z.HELD", "roms/gba/.pui-0123456789abcdef-1.new/a.srm"] {
            assert!(!wanted(private), "{private}");
        }
    }

    /// A state's picture shows that state: both come back, or neither does.
    #[test]
    fn a_picture_follows_its_state() {
        for rel in ["roms/savestates/gba/Game.pstate1", AUTO] {
            let png = format!("{rel}.png");
            let bytes = moment("new");
            let (_d, storage, root, b) = older_card("saves-picture", &[(rel, &bytes), (&png, b"picture")]);
            let plan = compare(&b.dir, &storage, &root).unwrap();
            // Newer than the comparison: the state stays, although its picture didn't change.
            put_bytes(&storage, rel, &moment("played"), WHEN + 500);
            restore(&plan, &storage, &root, WHEN + 600, "1", &Progress::default()).unwrap();
            assert_eq!(std::fs::read(storage.join(rel)).unwrap(), moment("played"), "{rel}");
            assert_eq!(std::fs::read(storage.join(&png)).unwrap(), b"PICTURE", "{rel}");
            // The state is older here, its picture is newer than the backup's: it still belongs to the one that goes.
            put_bytes(&storage, rel, &moment("old"), WHEN - 500);
            put_bytes(&storage, &png, b"PICTURE", WHEN + 500);
            let done = restore(&compare(&b.dir, &storage, &root).unwrap(), &storage, &root, WHEN + 700, "1", &Progress::default()).unwrap();
            assert_eq!((done.replaced, done.failed.len()), (2, 0), "{rel}: {done:?}");
            assert_eq!((std::fs::read(storage.join(rel)).unwrap(), std::fs::read(storage.join(&png)).unwrap()), (bytes, b"picture".to_vec()), "{rel}");
        }
    }

    /// The card has the backup's state without the picture and the note that belong to it. They come back only as long as that
    /// very state lies there: another one of the same length and time gets neither, whether it lay there all along or came since.
    #[test]
    fn a_picture_and_a_note_come_only_to_their_own_state() {
        for (rel, listed) in [("roms/savestates/gba/Game.pstate1", true), (AUTO, true), (AUTO, false)] {
            for (what, at_first, then) in [("the same", "aaaa", "aaaa"), ("another since", "aaaa", "bbbb"), ("another all along", "bbbb", "bbbb")] {
                let d = TestDir::new("saves-beside");
                let (storage, root) = (d.join("s"), d.join("backups"));
                let beside = [(format!("{rel}.png"), &b"picture"[..]), (format!("{rel}.battery-unsaved"), &b""[..])];
                put_bytes(&storage, rel, &moment("aaaa"), WHEN);
                beside.iter().for_each(|(name, bytes)| put_bytes(&storage, name, bytes, WHEN));
                let b = create(&storage, &root, &measure(&storage, &root, false).items, Reason::Manual, WHEN, "1", &Progress::default()).unwrap();
                assert_eq!(b.manifest.items.len(), 3);
                if !listed {
                    // The list of an older version has no digests.
                    let mut manifest = b.manifest.clone();
                    manifest.items.iter_mut().for_each(|i| i.sha256 = None);
                    std::fs::write(b.dir.join(MANIFEST), serde_json::to_vec(&manifest).unwrap()).unwrap();
                }
                beside.iter().for_each(|(name, _)| std::fs::remove_file(storage.join(name)).unwrap());
                put_bytes(&storage, rel, &moment(at_first), WHEN);
                let plan = compare(&b.dir, &storage, &root).unwrap();
                assert_eq!((plan.new.len(), plan.same), (2, 1), "{rel} {what}: {plan:?}");
                assert_eq!(moment(at_first).len(), moment(then).len());
                put_bytes(&storage, rel, &moment(then), WHEN);
                let before = crate::moments::tests::locks::all(&[&storage]);
                let done = restore(&plan, &storage, &root, WHEN + 60, "1", &Progress::default()).unwrap();
                assert!(done.failed.is_empty() && done.replaced == 0, "{rel} {what}: {done:?}");
                assert_eq!(std::fs::read(storage.join(rel)).unwrap(), moment(then), "{rel} {what}");
                if what == "the same" {
                    assert_eq!((done.put, done.kept), (2, 0), "{rel} {what}: {done:?}");
                    assert!(beside.iter().all(|(name, bytes)| std::fs::read(storage.join(name)).unwrap() == *bytes), "{rel}");
                } else {
                    assert_eq!((done.put, done.kept), (0, 2), "{rel} {what}: another state got the picture or the note");
                    assert!(crate::moments::tests::locks::all(&[&storage]) == before, "{rel} {what}");
                }
            }
        }
    }

    /// The same under the lock: nobody confirms a state that its game may be replacing.
    #[test]
    fn a_picture_alone_waits_for_the_games_lock() {
        let (_d, storage, root, b) = older_card("saves-beside-lock", &[(AUTO, &moment("new")), (&format!("{AUTO}.png"), b"picture")]);
        put_bytes(&storage, AUTO, &moment("new"), WHEN);
        std::fs::remove_file(storage.join(format!("{AUTO}.png"))).unwrap();
        let plan = compare(&b.dir, &storage, &root).unwrap();
        crate::moments::tests::locks::waits("a picture alone", &outside::data_dir(), &storage.join("roms/savestates/gba/Game"), &[&storage], &mut || {
            restore(&plan, &storage, &root, WHEN + 60, "1", &Progress::default()).unwrap().put == 1
        });
    }

    /// A picture whose state neither the backup nor the card can show stays out, and one that is here isn't replaced alone.
    #[test]
    fn a_picture_without_its_state_stays_out() {
        let png = format!("{AUTO}.png");
        let (_d, storage, root, b) = older_card("saves-orphan", &[(&png, b"picture")]);
        for here in [Some(&b"PICTURE"[..]), None] {
            match here {
                Some(bytes) => put_bytes(&storage, &png, bytes, WHEN - 500),
                None => std::fs::remove_file(storage.join(&png)).unwrap(),
            }
            let plan = compare(&b.dir, &storage, &root).unwrap();
            assert!(plan.nothing_to_do() && plan.keep == [png.clone()], "{plan:?}");
        }
    }

    // ---- Whose the files of an older version are ----

    const GBA: &str = "roms/gba/Game";
    const GBA_STATES: &str = "roms/savestates/gba/Game";

    fn mark(patches: Option<u64>) -> Vec<u8> {
        serde_json::to_vec(&crate::frozen::Mark { emulator: "pocket-core".into(), core: "mgba".into(), rom_bytes: 3, rom_mtime: 1, rom_hash: 7, patches, auto: None }).unwrap()
    }

    struct Old {
        _d: TestDir,
        storage: PathBuf,
        root: PathBuf,
        backup: PathBuf,
        /// `Game.patch-…`
        edition: String,
        key: String,
    }

    impl Old {
        fn compare(&self, answers: &Answers) -> RestorePlan {
            compare_as(&self.backup, &self.storage, &self.root, answers).unwrap()
        }

        fn restore(&self, plan: &RestorePlan) -> Restored {
            restore(plan, &self.storage, &self.root, WHEN + 9000, "1", &Progress::default()).unwrap()
        }

        fn say(&self, saves: Whose, states: Whose) -> Answers {
            Answers::from([(format!("saves:{GBA}"), saves), (format!("states:{GBA_STATES}"), states)])
        }

        fn text(&self, rel: &str) -> Option<String> {
            let bytes = std::fs::read(self.storage.join(rel)).ok()?;
            let bytes = if rel.ends_with(".auto.z") { crate::state_file::unpack_packed(&bytes).ok()? } else { bytes };
            Some(String::from_utf8_lossy(&bytes).into_owned())
        }

        fn everything(&self) -> BTreeMap<String, Vec<u8>> {
            let mut out = BTreeMap::new();
            let mut dirs = vec![self.storage.join("roms")];
            while let Some(dir) = dirs.pop() {
                for e in std::fs::read_dir(dir).unwrap().flatten() {
                    if e.path().is_dir() { dirs.push(e.path()) } else { _ = out.insert(e.path().display().to_string(), std::fs::read(e.path()).unwrap()) }
                }
            }
            out
        }

        fn sorted(&self) {
            for (group, base) in [(Group::Saves, GBA), (Group::States, GBA_STATES)] {
                assert!(softpatch::Places::note_original(&own_data(&self.storage), group, &self.storage.join(base)).unwrap());
            }
        }

        fn look(&self) -> softpatch::Ownership {
            let rom = self.storage.join("roms/gba/Game.gba");
            let stack = softpatch::legacy_stack(&rom);
            softpatch::Shared { data: &own_data(&self.storage), rom: &rom, core: "mgba", stack: &stack, saves: &self.storage.join("roms/gba"), states: &self.storage.join(GBA_STATES) }.look()
        }
    }

    /// A backup as 0.9.1 made it of a game with a patch beside it: everything the patch wrote is under the game's own name, the
    /// list has no sums and says nothing about it. The card has the game and the patch, and nothing else yet.
    fn from_091(name: &str) -> Old {
        let d = TestDir::new(name);
        let (storage, root) = (d.join("s"), d.join("backups"));
        put(&storage, "roms/gba/Game.gba", "rom", WHEN - 90_000);
        put(&storage, "roms/gba/Game.ips", "PATCHEOF", WHEN - 90_000);
        let patches = [storage.join("roms/gba/Game.ips")];
        let key = softpatch::patch_key(&patches).unwrap();
        put(&storage, &format!("{GBA}.srm"), "A save", WHEN);
        put(&storage, &format!("{GBA}.rtc"), "A clock", WHEN);
        put(&storage, &format!("{GBA_STATES}.pstate1"), "A slot", WHEN);
        put_bytes(&storage, &format!("{GBA_STATES}.pstate.auto.z"), &moment("A moment"), WHEN);
        put(&storage, &format!("{GBA_STATES}.pstate.auto.z.png"), "A picture", WHEN);
        put_bytes(&storage, &format!("{GBA_STATES}.pstate.auto.z.mark"), &mark(Some(crate::frozen::patch_stack_of(&patches))), WHEN);
        let mut b = create(&storage, &root, &measure(&storage, &root, false).items, Reason::Manual, WHEN, "0.9.1", &Progress::default()).unwrap();
        assert_eq!(b.manifest.unsorted.take(), Some(vec![format!("saves:{GBA}"), format!("states:{GBA_STATES}")]), "a backup of now says what isn't sorted");
        assert_eq!(b.manifest.items.len(), 6);
        b.manifest.items.iter_mut().for_each(|i| i.sha256 = None);
        std::fs::write(b.dir.join(MANIFEST), serde_json::to_vec(&b.manifest).unwrap()).unwrap();
        for item in &b.manifest.items {
            std::fs::remove_file(storage.join(&item.path)).unwrap();
        }
        Old { _d: d, storage, root, backup: b.dir, edition: softpatch::stem_with_key("Game", &key), key }
    }

    /// The old backup beside a card where the original, this patch and another one have files of their own, all of them older:
    /// nothing comes back on the time alone, the question changes nothing, and the answer decides the place.
    #[test]
    fn an_old_backup_waits_until_it_is_said_whose_its_files_are() {
        let o = from_091("whose");
        put(&o.storage, "roms/gba/patches/Game/Other.ips", "PATCHother", WHEN - 90_000);
        o.sorted();
        let other = softpatch::stem_with_key("Game", &softpatch::patch_key(&[o.storage.join("roms/gba/patches/Game/Other.ips")]).unwrap());
        for (stem, who) in [("Game", "O"), (o.edition.as_str(), "a"), (other.as_str(), "B")] {
            put(&o.storage, &format!("roms/gba/{stem}.srm"), &format!("{who} save"), WHEN - 500);
            put(&o.storage, &format!("roms/savestates/gba/{stem}.pstate1"), &format!("{who} slot"), WHEN - 500);
            put_bytes(&o.storage, &format!("roms/savestates/gba/{stem}.pstate.auto.z"), &moment(&format!("{who} moment")), WHEN - 500);
        }
        let was = o.everything();
        let plan = o.compare(&Answers::new());
        assert!(plan.nothing_to_do() && plan.keep.is_empty() && plan.waiting.is_empty(), "{plan:?}");
        assert_eq!(plan.unsorted.iter().map(|u| (u.group, u.name.as_str(), u.files)).collect::<Vec<_>>(), [(Group::Saves, "Game", 2), (Group::States, "Game", 3)]);
        assert_eq!(plan.unsorted[0].editions.iter().map(|(label, _)| label.as_str()).collect::<Vec<_>>(), ["Game.ips", "Other"]);
        assert_eq!(o.restore(&plan).replaced, 0);
        assert_eq!(o.everything(), was, "asked and called off");

        // Left where they are: said so, and nothing written.
        let plan = o.compare(&o.say(Whose::Stay, Whose::Stay));
        assert!(plan.nothing_to_do() && plan.unsorted.is_empty() && plan.waiting.len() == 6, "{plan:?}");
        assert_eq!(o.restore(&plan).waiting, 6);
        assert_eq!(o.everything(), was);

        let done = o.restore(&o.compare(&o.say(Whose::Edition(o.key.clone()), Whose::Edition(o.key.clone()))));
        assert_eq!((done.put, done.replaced, done.failed.len()), (3, 3, 0), "{done:?}");
        for (stem, who) in [("Game", "O"), (o.edition.as_str(), "A"), (other.as_str(), "B")] {
            assert_eq!(o.text(&format!("roms/gba/{stem}.srm")), Some(format!("{who} save")));
            assert_eq!(o.text(&format!("roms/savestates/gba/{stem}.pstate1")), Some(format!("{who} slot")));
            assert_eq!(o.text(&format!("roms/savestates/gba/{stem}.pstate.auto.z")), Some(format!("{who} moment")));
        }
        assert_eq!(o.text(&format!("roms/gba/{}.rtc", o.edition)).as_deref(), Some("A clock"));
        assert_eq!(o.text(&format!("roms/savestates/gba/{}.pstate.auto.z.png", o.edition)).as_deref(), Some("A picture"));
        assert!(o.storage.join(format!("roms/savestates/gba/{}.pstate.auto.z.mark", o.edition)).is_file(), "its mark speaks of this patch");
        assert!(!o.storage.join(format!("{GBA_STATES}.pstate.auto.z.mark")).exists());
        assert_eq!(o.look(), softpatch::Ownership::Clear, "the next start asks nothing");
        let plan = o.compare(&Answers::new());
        assert!(plan.unsorted.is_empty() && plan.nothing_to_do(), "all of it is there: {plan:?}");
    }

    /// Said to be the original's: its newer Continue stays, an older one goes to a kept name and never gets the patch's mark.
    #[test]
    fn a_mark_never_comes_to_a_continue_it_does_not_speak_of() {
        for (age, wins) in [(WHEN + 500, false), (WHEN - 500, true)] {
            let o = from_091("whose-original");
            o.sorted();
            put_bytes(&o.storage, &format!("{GBA_STATES}.pstate.auto.z"), &moment("O moment"), age);
            if wins {
                put_bytes(&o.storage, &format!("{GBA_STATES}.pstate.auto.z.mark"), &mark(Some(77)), age);
            }
            let done = o.restore(&o.compare(&o.say(Whose::Stay, Whose::Original)));
            assert_eq!(done.failed.len(), 0, "{done:?}");
            assert_eq!(o.text(&format!("{GBA_STATES}.pstate.auto.z")).as_deref(), Some(if wins { "A moment" } else { "O moment" }));
            assert!(!o.storage.join(format!("{GBA_STATES}.pstate.auto.z.mark")).exists(), "neither the patch's nor the one of the moment that went");
            let copied = done.before.iter().flat_map(|b| &b.manifest.items).any(|i| i.path.ends_with(MARK));
            assert_eq!(copied, wins, "what goes is in the copy");
            assert_eq!(o.text(&format!("{GBA}.srm")), None);
        }
    }

    /// A mark comes with its Continue, or to the very same one, and one that couldn't be put back takes its mark with it.
    #[test]
    fn a_mark_follows_its_continue() {
        let (auto, marked) = (AUTO.to_string(), format!("{AUTO}{MARK}"));
        let (one, two) = (mark(Some(0)), mark(None));
        let (_d, storage, root, b) = older_card("mark-with", &[(&auto, &moment("new")), (&marked, &one)]);
        put_bytes(&storage, &marked, &two, WHEN - 500);
        let plan = compare(&b.dir, &storage, &root).unwrap();
        let lock = outside::lock(&outside::data_dir(), &storage.join(GBA_STATES)).unwrap().unwrap();
        let done = restore(&plan, &storage, &root, WHEN, "1", &Progress::default()).unwrap();
        assert_eq!((done.replaced, done.failed.len()), (0, 2), "{done:?}");
        assert_eq!(std::fs::read(storage.join(&marked)).unwrap(), two);
        drop(lock);
        let done = restore(&plan, &storage, &root, WHEN + 60, "1", &Progress::default()).unwrap();
        assert_eq!((done.replaced, done.failed.len()), (2, 0), "{done:?}");
        assert_eq!(std::fs::read(storage.join(&marked)).unwrap(), one);

        // The same Continue without a mark gets it, another one doesn't.
        for (text, gets) in [("new", true), ("another", false)] {
            let _ = std::fs::remove_file(storage.join(&marked));
            put_bytes(&storage, &auto, &moment(text), WHEN + 900);
            let done = restore(&compare(&b.dir, &storage, &root).unwrap(), &storage, &root, WHEN + 120, "1", &Progress::default()).unwrap();
            assert_eq!(done.failed.len(), 0, "{done:?}");
            assert_eq!(storage.join(&marked).is_file(), gets, "{text}");
        }
    }

    /// The card's own old files aren't sorted: nothing comes beside or over them. A backup of now says whose its files are, so
    /// nobody is asked; and what changes after the comparison stays.
    #[test]
    fn what_is_known_is_not_asked_and_what_is_open_is_not_touched() {
        let o = from_091("whose-open");
        put(&o.storage, &format!("{GBA}.srm"), "of whom?", WHEN - 500);
        let plan = o.compare(&o.say(Whose::Edition(o.key.clone()), Whose::Stay));
        assert!(plan.nothing_to_do() && plan.waiting.len() == 6, "{plan:?}");

        o.sorted();
        put(&o.storage, &format!("roms/gba/{}.srm", o.edition), "A of now", WHEN - 500);
        let b = create(&o.storage, &o.root, &measure(&o.storage, &o.root, false).items, Reason::Manual, WHEN + 60, "1", &Progress::default()).unwrap();
        assert_eq!(b.manifest.unsorted, Some(Vec::new()));
        for rel in [format!("{GBA}.srm"), format!("roms/gba/{}.srm", o.edition)] {
            put(&o.storage, &rel, "older", WHEN - 9000);
        }
        let plan = compare(&b.dir, &o.storage, &o.root).unwrap();
        assert!(plan.unsorted.is_empty() && plan.replace.len() == 2, "{plan:?}");
        put(&o.storage, &format!("{GBA}.srm"), "later", WHEN - 9000);
        let done = o.restore(&plan);
        assert_eq!((done.replaced, done.kept), (1, 1), "{done:?}");
        assert_eq!(o.text(&format!("{GBA}.srm")).as_deref(), Some("later"));
        assert_eq!(o.text(&format!("roms/gba/{}.srm", o.edition)).as_deref(), Some("A of now"));
    }

    /// The original's save comes back to a fresh card with the game and the patch on it: the next start knows whose it is.
    #[test]
    fn a_save_that_is_known_to_be_the_originals_is_not_asked_about_again() {
        let o = from_091("whose-fresh");
        let done = o.restore(&o.compare(&o.say(Whose::Original, Whose::Original)));
        assert_eq!((done.put, done.failed.len()), (5, 0), "{done:?}");
        assert_eq!(o.look(), softpatch::Ownership::Clear);
        assert_eq!(o.text(&format!("{GBA}.srm")).as_deref(), Some("A save"));
    }

    /// A game nobody ever patched is put back as always, from an old backup too.
    #[test]
    fn a_game_without_a_patch_is_never_asked_about() {
        let o = from_091("whose-plain");
        std::fs::remove_file(o.storage.join("roms/gba/Game.ips")).unwrap();
        let list = o.backup.join(MANIFEST);
        let mut m: Manifest = serde_json::from_slice(&std::fs::read(&list).unwrap()).unwrap();
        m.items.retain(|i| !i.path.ends_with(MARK));
        std::fs::write(&list, serde_json::to_vec(&m).unwrap()).unwrap();
        let plan = o.compare(&Answers::new());
        assert!(plan.unsorted.is_empty() && plan.new.len() == 5, "{plan:?}");
    }
}
