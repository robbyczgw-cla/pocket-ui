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
//! is copied to a backup of its own first (`Reason::BeforeRestore`). Every call reads and writes files: run them on a thread.

use std::collections::HashSet;
use std::io::Read;
#[cfg(not(feature = "brick"))]
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, UNIX_EPOCH};

use crate::backup::Reason;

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

fn is_save_name(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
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
    if !plain {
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
            let child = format!("{rel}/{name}");
            let Ok(kind) = e.file_type() else { continue };
            if kind.is_dir() {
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
        let manifest = Manifest { version: 1, created: now, reason, app: app.to_string(), items: held, unreadable };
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
}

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
    match &item.sha256 {
        Some(digest) => crate::signed_data::sha256_file(here).is_ok_and(|h| h.eq_ignore_ascii_case(digest)),
        None => same_bytes(here, held),
    }
}

pub fn compare(backup: &Path, storage: &Path, root: &Path) -> Result<RestorePlan, String> {
    let manifest: Manifest = serde_json::from_slice(&std::fs::read(backup.join(MANIFEST)).map_err(|e| format!("{MANIFEST}: {e}"))?)
        .map_err(|e| format!("The backup's list can't be read ({e}). Nothing was changed."))?;
    let mut plan = RestorePlan { dir: backup.to_path_buf(), new: Vec::new(), replace: Vec::new(), keep: Vec::new(), same: 0, damaged: 0, free: None, needed: 0 };
    // PSP save slots of which the backup lacks a file: one that couldn't be read when it was made, or one refused below.
    let mut broken: HashSet<String> = manifest.unreadable.iter().filter_map(|p| psp_slot(p)).map(str::to_string).collect();
    for item in manifest.items {
        let stored_ok = item.stored.starts_with("files/") && Path::new(&item.stored).components().all(|c| matches!(c, std::path::Component::Normal(_)));
        let held = backup.join(&item.stored);
        if !wanted(&item.path) || !stored_ok || !held.symlink_metadata().is_ok_and(|m| m.is_file() && m.len() == item.bytes) {
            plan.damaged += 1;
            broken.extend(psp_slot(&item.path).map(str::to_string));
            continue;
        }
        let here = storage.join(&item.path);
        let Ok(m) = here.symlink_metadata() else {
            plan.new.push(item);
            continue;
        };
        let now = seconds(&m);
        if !m.is_file() {
            plan.keep.push(item.path);
        } else if m.len() == item.bytes && same_content(&here, &held, &item, now) {
            plan.same += 1;
        } else if now + SAME_TIME >= item.modified {
            plan.keep.push(item.path);
        } else {
            plan.replace.push(item);
        }
    }
    // A PSP save the backup doesn't hold whole stays out whole: PARAM.SFO and the pictures without their data, or beside
    // another save's data, are a save the game never wrote.
    plan.damaged += hold_slots(&mut plan.new, &mut plan.replace, &broken).len();
    // A PSP save with a file that stays (newer on the card) stays whole: no older DATA.BIN beside a newer PARAM.SFO.
    let held: HashSet<String> = plan.keep.iter().filter_map(|p| psp_slot(p)).map(str::to_string).collect();
    let more = hold_slots(&mut plan.new, &mut plan.replace, &held);
    plan.keep.extend(more);
    // The copies of what is replaced go to `root`, the new versions in place. Both on one card is the common case, counted so.
    if let Some((free, cluster)) = room(root) {
        plan.free = Some(free);
        plan.needed = needed(&plan.new, cluster) + 2 * needed(&plan.replace, cluster);
    }
    Ok(plan)
}

/// Takes the files of the PSP save slots in `held` out of `new` and `replace`: the game reads a slot's files together, so a
/// slot of which one file stays on the card stays whole. The paths taken out, for `keep`.
fn hold_slots(new: &mut Vec<Item>, replace: &mut Vec<Item>, held: &HashSet<String>) -> Vec<String> {
    let mut out = Vec::new();
    if held.is_empty() {
        return out;
    }
    for list in [new, replace] {
        list.retain(|i| {
            let hold = psp_slot(&i.path).is_some_and(|s| held.contains(s));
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
    pub failed: Vec<String>,
    pub stopped: bool,
    /// Holds what was replaced.
    pub before: Option<SavesBackup>,
}

/// Puts a compared backup back. A file goes in under a temporary name, synced, and is renamed, so a power cut leaves the
/// old or the new one. A file that can't be written (a name exFAT refuses), can't be synced, or no longer has the size the
/// backup's list gives (changed since the comparison) is named in the result and the others go on.
pub fn restore(plan: &RestorePlan, storage: &Path, root: &Path, now: u64, app: &str, progress: &Progress) -> Result<Restored, String> {
    // The save may have changed since the comparison (Syncthing, another game): what is newer now stays, with the rest of
    // its PSP save slot (`hold_slots`).
    let mut new: Vec<Item> = plan.new.clone();
    let (mut replace, newer): (Vec<Item>, Vec<Item>) = plan.replace.iter().cloned().partition(|i| !newer_here(&storage.join(&i.path), i));
    let held: HashSet<String> = newer.iter().filter_map(|i| psp_slot(&i.path)).map(str::to_string).collect();
    let mut kept = plan.keep.len() + newer.len() + hold_slots(&mut new, &mut replace, &held).len();
    let before = if replace.is_empty() {
        None
    } else {
        let b = create(storage, root, &replace, Reason::BeforeRestore, now, app, progress)?;
        // What could not be copied away is not overwritten, nor the rest of its PSP save slot.
        let (keep, unreadable): (Vec<Item>, Vec<Item>) = std::mem::take(&mut replace).into_iter().partition(|i| !b.manifest.unreadable.contains(&i.path));
        replace = keep;
        let held: HashSet<String> = unreadable.iter().filter_map(|i| psp_slot(&i.path)).map(str::to_string).collect();
        kept += unreadable.len() + hold_slots(&mut new, &mut replace, &held).len();
        Some(b)
    };
    let all: Vec<&Item> = new.iter().chain(&replace).collect();
    progress.total.store(all.len(), Ordering::Relaxed);
    progress.done.store(0, Ordering::Relaxed);
    let (mut put, mut replaced, mut failed, mut stopped) = (0, 0, Vec::new(), false);
    // Names this restore has put back: one that is "there already" because of them is a twin on a file system without case.
    let mut back: HashSet<String> = HashSet::new();
    // A PSP save is one slot folder of files the game reads together (`DATA.BIN`, `PARAM.SFO`): all of them are copied and
    // checked before the first is renamed, and a stop waits for the slot. Every other file is a unit of its own.
    let mut units: Vec<Vec<usize>> = Vec::new();
    let mut slot_unit: std::collections::HashMap<&str, usize> = std::collections::HashMap::new();
    for (i, item) in all.iter().enumerate() {
        match psp_slot(&item.path) {
            Some(slot) if slot_unit.contains_key(slot) => units[slot_unit[slot]].push(i),
            slot => {
                if let Some(slot) = slot {
                    slot_unit.insert(slot, units.len());
                }
                units.push(vec![i]);
            }
        }
    }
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
        // 1. Every file of the unit copied beside its place, synced and checked.
        let mut staged: Vec<(&Item, PathBuf, PathBuf, bool)> = Vec::new();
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
                Ok(_) => staged.push((item, to, tmp, is_new)),
                Err(CopyError::Source(e)) | Err(CopyError::Target(e)) => {
                    eprintln!("backup: {}: {e}", item.path);
                    left = Some(Left::Failed);
                }
            }
            if left.is_some() {
                break;
            }
            // Looked at again as late as it can be: the copy took time, and a save may have arrived during it.
            if !is_new && newer_here(&staged.last().unwrap().1, item) {
                left = Some(Left::Stays { twin: false });
                break;
            }
        }
        if let Some(left) = left {
            for (_, _, tmp, _) in &staged {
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
        for (item, to, tmp, is_new) in staged {
            // A file compared as missing has no copy in Before restore: what arrived during the copy can't be replaced at all.
            let result = if is_new { crate::fsutil::rename_no_replace(&tmp, &to) } else { std::fs::rename(&tmp, &to) };
            match result {
                Ok(()) => renamed.push((item, to, is_new)),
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
    Ok(Restored { put, replaced, kept, failed, stopped, before })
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

    const WHEN: u64 = 1_792_744_800;

    fn put(root: &Path, rel: &str, text: &str, time: u64) {
        let p = root.join(rel);
        std::fs::create_dir_all(p.parent().unwrap()).unwrap();
        std::fs::write(&p, text).unwrap();
        set_age(&p, time);
    }

    /// `/storage` as on a device with some of everything, what must go and what must never.
    fn sample(storage: &Path) {
        for rel in SAVES {
            put(storage, rel, rel, WHEN);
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
        assert_eq!(p.bytes, SAVES.iter().map(|s| s.len() as u64).sum::<u64>());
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
            assert_eq!(std::fs::read_to_string(fresh.join(rel)).unwrap(), *rel);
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
            let manifest = Manifest { version: 1, created: 1000, reason: Reason::Manual, app: "1".into(), items: vec![item], unreadable: Vec::new() };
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
        let e = crate::fsutil::rename_no_replace(&a, &b).unwrap_err();
        assert_eq!(e.kind(), std::io::ErrorKind::AlreadyExists);
        assert_eq!((std::fs::read_to_string(&a).unwrap().as_str(), std::fs::read_to_string(&b).unwrap().as_str()), ("backup", "arrived"));
        crate::fsutil::rename_no_replace(&a, &c).unwrap();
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

    /// The folder sync after a restore's rename fails for real (EIO): that file is named as failed, not counted as put back
    /// (review on the first fix: the folder sync's answer was dropped).
    #[test]
    fn a_restored_file_whose_folder_could_not_be_synced_is_not_counted() {
        let d = TestDir::new("saves-dir-sync");
        let (storage, root) = (d.join("s"), d.join("backups"));
        put(&storage, "roms/gba/A.srm", "from the backup", WHEN);
        let items = measure(&storage, &root, false).items;
        let b = create(&storage, &root, &items, Reason::Manual, WHEN, "1", &Progress::default()).unwrap();
        put(&storage, "roms/gba/A.srm", "older", WHEN - 3600);
        let plan = compare(&b.dir, &storage, &root).unwrap();
        crate::fsutil::dir_syncs_fail(true);
        let done = restore(&plan, &storage, &root, WHEN, "1", &Progress::default());
        crate::fsutil::dir_syncs_fail(false);
        let done = done.unwrap();
        assert_eq!((done.replaced, done.failed.as_slice()), (0, &["roms/gba/A.srm".to_string()][..]), "{done:?}");
    }

    #[test]
    fn scummvm_saves_go_in_with_any_ending_and_nothing_beside_them() {
        for name in ["monkey.s01", "atlantis.012", "no-ending"] {
            assert!(wanted(&format!(".local/share/scummvm/saves/{name}")), "{name}");
        }
        assert!(!wanted(".local/share/scummvm/saves") && !wanted(".local/share/scummvm/savesx/monkey.s01") && !wanted(".local/share/scummvm/monkey.s01"));
    }
}
