//! BIOS files from the player's RomM server (docs/ROMM.md "BIOS files", docs/user/romm.md). RomM keeps firmware per
//! platform (`GET /api/firmware`, scope `firmware.read`); this Pocket copies the ones it doesn't have into the BIOS folder
//! its emulators read (`hostsys::bios_dirs`: `/storage/roms/bios` on a handheld, the `bios` folder of the games folder on
//! Android).
//!
//! * **When.** After the first download of a RomM game of a system, its BIOS files come before the game starts
//!   ([`fetch_missing`] for that system, once per system: [`State::checked`]); and from Settings → RomM → Download BIOS
//!   files, for every system of this Pocket RomM has firmware for. Neither ever stops a game from starting.
//! * **Safe on the card.** A file already in a BIOS folder (in any case of letters) is never replaced; RomM's name must be
//!   a plain file name ([`safe_name`]: no folders, nothing hidden, nothing a FAT card refuses), so nothing is written
//!   outside the BIOS folder. A file grows as `<bios>/.pocket-ui-romm/<id>.part`, its size and MD5 are checked against
//!   RomM's, and it is renamed into place only when nothing is there; a part that failed is deleted.
//! * **Where in the folder.** Under the name and folder the emulators look for ([`place`]): Dreamcast's and NAOMI's
//!   files in `dc/`, a known file under its known spelling (`bios_CD_U.bin`), anything else as RomM names it.
//! * **Pairing.** [`SCOPE`] is part of `romm::SCOPES`. A pairing RomM didn't allow it (an older pairing, or one whose
//!   approval left it out) gets 403: [`State::refused`] is kept, and the page offers to pair again. A new pairing starts
//!   with a fresh state ([`forget`]).
//!
//! Every function here that talks to the server or touches a file blocks: a worker's job, never the UI thread.

use std::path::{Path, PathBuf};
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

use crate::romm::{encode_segment, Failure, Fetched, Net, PARTS_DIR, RESERVE};

/// What RomM must allow for its BIOS files.
pub const SCOPE: &str = "firmware.read";
/// What this module remembers, in `<data>/romm/`.
const STATE_FILE: &str = "bios.json";
/// A file larger than this is no BIOS a handheld emulator reads (a PS2 BIOS is 4 MB).
pub const MAX_BYTES: u64 = 256 << 20;

/// What the BIOS downloads remember between starts.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    /// RomM answered 403: this pairing may not read BIOS files. Pairing again asks for them.
    #[serde(default)]
    pub refused: bool,
    /// Systems whose BIOS files were looked for after a game's first download (each only once).
    #[serde(default)]
    pub checked: Vec<String>,
}

fn state_path(data_dir: &Path) -> PathBuf {
    crate::romm::dir(data_dir).join(STATE_FILE)
}

/// The state kept on the card (none yet: nothing refused, nothing checked).
pub fn state(data_dir: &Path) -> State {
    std::fs::read(state_path(data_dir)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

/// Changes the state, one writer at a time.
pub fn update(data_dir: &Path, f: impl FnOnce(&mut State)) -> State {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|p| p.into_inner());
    let mut s = state(data_dir);
    let before = s.clone();
    f(&mut s);
    if s != before {
        let _ = std::fs::create_dir_all(crate::romm::dir(data_dir));
        if let Ok(json) = serde_json::to_vec(&s) {
            let _ = crate::fsutil::write_atomic(&state_path(data_dir), &json);
        }
    }
    s
}

/// A new pairing or an unpairing: what the old pairing was allowed, and which systems were looked at, no longer count.
pub fn forget(data_dir: &Path) {
    let _ = std::fs::remove_file(state_path(data_dir));
}

// ---- RomM's side --------------------------------------------------------------------------------------------------

/// One BIOS file on the server.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Firmware {
    pub id: u64,
    /// RomM's platform it belongs to.
    pub platform_id: u64,
    /// The file's name on the server.
    pub name: String,
    pub size: u64,
    /// RomM's MD5, in small letters (None: RomM gave none).
    pub md5: Option<String>,
}

#[derive(Deserialize)]
struct FirmwareJson {
    id: u64,
    platform_id: u64,
    #[serde(default)]
    file_name: String,
    #[serde(default)]
    file_size_bytes: u64,
    #[serde(default)]
    md5_hash: Option<String>,
    #[serde(default)]
    missing_from_fs: bool,
}

#[derive(Deserialize)]
struct PlatformJson {
    id: u64,
    #[serde(default)]
    slug: String,
    #[serde(default)]
    fs_slug: String,
    #[serde(default)]
    name: String,
}

fn answer_json<T: serde::de::DeserializeOwned>(a: &crate::romm::Answer) -> Result<T, Failure> {
    if let Some(f) = a.failure() {
        return Err(f);
    }
    serde_json::from_slice(&a.body).map_err(|_| Failure::NotRomm)
}

/// Every BIOS file RomM has (`GET /api/firmware`), the ones it lists as missing from its disk left out. 403: this
/// pairing may not read them ([`Failure::NoAccess`]); 404: a server without firmware has none.
pub fn list(net: &dyn Net, server: &str, token: &str) -> Result<Vec<Firmware>, Failure> {
    let a = net.call("GET", &format!("{server}/api/firmware"), Some(token), None);
    if a.status == 404 {
        return Ok(Vec::new());
    }
    let all: Vec<FirmwareJson> = answer_json(&a)?;
    Ok(all
        .into_iter()
        .filter(|f| !f.missing_from_fs)
        .map(|f| Firmware {
            id: f.id,
            platform_id: f.platform_id,
            name: f.file_name,
            size: f.file_size_bytes,
            md5: f.md5_hash.map(|h| h.to_ascii_lowercase()).filter(|h| h.len() == 32 && h.bytes().all(|b| b.is_ascii_hexdigit())),
        })
        .collect())
}

/// RomM's platforms with our system for each (`GET /api/platforms`, `romm::system_for`); platforms this Pocket has no
/// system for are left out.
pub fn platforms(net: &dyn Net, server: &str, token: &str, systems: &[crate::library::SysInfo]) -> Result<Vec<(u64, String)>, Failure> {
    let a = net.call("GET", &format!("{server}/api/platforms"), Some(token), None);
    let all: Vec<PlatformJson> = answer_json(&a)?;
    Ok(all.into_iter().filter_map(|p| crate::romm::system_for(&p.slug, &p.fs_slug, &p.name, systems).map(|s| (p.id, s))).collect())
}

// ---- the card's side ----------------------------------------------------------------------------------------------

/// A name that is safe as one file in the BIOS folder: no folders (`/`, `\`), not `.`/`..` or hidden, nothing a FAT card
/// refuses, no spaces at its ends, not empty.
pub fn safe_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= 255
        && !name.starts_with('.')
        && name.trim() == name
        && !name.chars().any(|c| c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|'))
}

/// Where RomM's file `name` goes in the BIOS folder, relative to it; None for a name that isn't [`safe_name`]. A file the
/// systems' table knows (`hostsys::SYSTEMS`) goes where and as it says: in the folder root when it lists it there, else
/// in its folder (NAOMI's `dc/naomi.zip`). Then the players' list (`document_library::bios_file`: Dreamcast's files in
/// `dc/`). Anything else keeps RomM's name, in the folder root.
pub fn place(name: &str) -> Option<PathBuf> {
    if !safe_name(name) {
        return None;
    }
    let known: Vec<&'static str> = crate::hostsys::SYSTEMS
        .iter()
        .flat_map(|s| s.bios.iter().flat_map(|b| b.files.iter().copied()))
        .filter(|f| f.rsplit('/').next().is_some_and(|leaf| leaf.eq_ignore_ascii_case(name)))
        .collect();
    if let Some(f) = known.iter().find(|f| !f.contains('/')).or_else(|| known.first()) {
        return Some(PathBuf::from(f));
    }
    if let Some((_, dest, _)) = crate::document_library::bios_file(name) {
        if dest.split('/').all(safe_name) {
            return Some(PathBuf::from(dest));
        }
    }
    Some(PathBuf::from(name))
}

/// [`place`] of a file of RomM's. A BIOS under one of its other names (`document_library::bios_aliases`) takes the known
/// name only at the BIOS's size: another file of that name keeps its own, so it never stands where the real one goes.
fn place_of(fw: &Firmware) -> Option<PathBuf> {
    use crate::document_library::{bios_aliases, bios_file};
    let alias = bios_file(&fw.name).filter(|(_, kept, _)| bios_aliases(kept).iter().any(|a| a.eq_ignore_ascii_case(&fw.name)));
    match alias {
        Some((_, _, size)) if fw.size != size as u64 => safe_name(&fw.name).then(|| PathBuf::from(&fw.name)),
        _ => place(&fw.name),
    }
}

/// Which of two files for one place comes, the greater: one of the BIOS's size, then one that has its known name.
fn rank(fw: &Firmware) -> (bool, bool) {
    crate::document_library::bios_file(&fw.name).map_or((false, false), |(_, kept, size)| {
        (fw.size == size as u64, kept.rsplit('/').next().is_some_and(|leaf| leaf.eq_ignore_ascii_case(&fw.name)))
    })
}

/// The entry `name` of `dir` in any case of letters (the exact name first).
fn child_ci(dir: &Path, name: &str) -> Option<PathBuf> {
    let exact = dir.join(name);
    if exact.symlink_metadata().is_ok() {
        return Some(exact);
    }
    std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|p| p.file_name().and_then(|n| n.to_str()).is_some_and(|n| n.eq_ignore_ascii_case(name)))
}

/// What is at `rel` in `dir`, matching each part's letters in any case (a card set up on a computer: `BIOS/DC/DC_BOOT.BIN`).
fn find_ci(dir: &Path, rel: &Path) -> Option<PathBuf> {
    let mut at = dir.to_path_buf();
    for part in rel.components() {
        at = child_ci(&at, part.as_os_str().to_str()?)?;
    }
    Some(at)
}

/// Whether something is at `rel` in any of the BIOS folders, in any case of letters.
pub fn on_card(rel: &Path, bios_dirs: &[PathBuf]) -> bool {
    bios_dirs.iter().any(|d| find_ci(d, rel).is_some())
}

/// Downloads one BIOS file to `rel` in `bios_dir`. Ok(true): it is there now; Ok(false): something was there already (or
/// came meanwhile) and was left as it is. The part is deleted on every failure.
pub fn fetch_one(net: &dyn Net, server: &str, token: &str, fw: &Firmware, bios_dir: &Path, rel: &Path, stop: &AtomicBool) -> Result<bool, Failure> {
    if rel.components().any(|c| !matches!(c, std::path::Component::Normal(n) if n.to_str().is_some_and(safe_name))) {
        return Err(Failure::CantWrite);
    }
    if find_ci(bios_dir, rel).is_some() {
        return Ok(false);
    }
    if fw.size > MAX_BYTES {
        return Err(Failure::WrongSize);
    }
    let parts = bios_dir.join(PARTS_DIR);
    std::fs::create_dir_all(&parts).map_err(|_| Failure::CantWrite)?;
    let part = parts.join(format!("{}.part", fw.id));
    let _ = std::fs::remove_file(&part);
    let result = transfer(net, server, token, fw, &part, stop).and_then(|()| {
        let dest = bios_dir.join(rel);
        let folder = dest.parent().ok_or(Failure::CantWrite)?;
        std::fs::create_dir_all(folder).map_err(|_| Failure::CantWrite)?;
        // Into place only when nothing is there now, in any case of letters.
        if find_ci(bios_dir, rel).is_some() {
            return Ok(false);
        }
        std::fs::rename(&part, &dest).map_err(|_| Failure::CantWrite)?;
        Ok(true)
    });
    let _ = std::fs::remove_file(&part);
    let _ = std::fs::remove_dir(&parts);
    result
}

/// The bytes into `part`, checked against RomM's size and MD5.
fn transfer(net: &dyn Net, server: &str, token: &str, fw: &Firmware, part: &Path, stop: &AtomicBool) -> Result<(), Failure> {
    if let Some((free, _)) = crate::storage_space::free_space(part.parent().unwrap_or(part)) {
        let need = fw.size + RESERVE;
        if free < need {
            return Err(Failure::NoRoom(need - free));
        }
    }
    let url = format!("{server}/api/firmware/{}/content/{}", fw.id, encode_segment(&fw.name));
    match net.fetch(&url, token, part, fw.size, stop, &|_| {}) {
        Fetched::Done => {}
        Fetched::Status(s) => return Err(Failure::of_status(s).unwrap_or(Failure::Broke)),
        Fetched::Unreachable => return Err(Failure::Unreachable),
        Fetched::Unanswered(why) => return Err(why),
        Fetched::Broke => return Err(Failure::Broke),
        Fetched::Stopped => return Err(Failure::Stopped),
        Fetched::NoSpace => return Err(Failure::NoRoom(fw.size + RESERVE)),
        Fetched::CantWrite => return Err(Failure::CantWrite),
    }
    let len = std::fs::metadata(part).map_err(|_| Failure::CantWrite)?.len();
    if len == 0 || (fw.size > 0 && len != fw.size) {
        return Err(Failure::WrongSize);
    }
    if let Some(want) = &fw.md5 {
        if crate::md5::file_hex(part).map_err(|_| Failure::CantWrite)? != *want {
            return Err(Failure::WrongSize);
        }
    }
    Ok(())
}

// ---- the whole run ------------------------------------------------------------------------------------------------

/// What a run did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    /// Files put in the BIOS folder now, where they went.
    pub downloaded: Vec<PathBuf>,
    /// Files RomM has that were already here.
    pub already: usize,
    /// Files that couldn't come (a wrong size or checksum, the server's error for that file).
    pub failed: usize,
    /// Files RomM names in a way that can't be a file here (left out).
    pub unsafe_names: usize,
}

impl Report {
    /// RomM had BIOS files for this Pocket's systems.
    pub fn offered(&self) -> usize {
        self.downloaded.len() + self.already + self.failed + self.unsafe_names
    }
}

/// Downloads RomM's BIOS files that none of `bios_dirs` has, into the first of them. `only`: one system's (after a game's
/// first download), else every system of this Pocket. `progress(done, total)` after each file. A 403 keeps
/// [`State::refused`]; an answer clears it. One failed file doesn't stop the others; no network, a token RomM no longer
/// takes, a full card or `stop` end the run. One run at a time in the whole program: a second one (the page's button
/// during a first download's) waits, then finds the first one's files there.
#[allow(clippy::too_many_arguments)]
pub fn fetch_missing(
    net: &dyn Net,
    server: &str,
    token: &str,
    data_dir: &Path,
    systems: &[crate::library::SysInfo],
    only: Option<&str>,
    bios_dirs: &[PathBuf],
    stop: &AtomicBool,
    progress: &dyn Fn(usize, usize),
) -> Result<Report, Failure> {
    let Some(target) = bios_dirs.first() else { return Err(Failure::CantWrite) };
    static ONE_RUN: Mutex<()> = Mutex::new(());
    let _one = ONE_RUN.lock().unwrap_or_else(|p| p.into_inner());
    let firmware = match list(net, server, token) {
        Err(Failure::NoAccess) => {
            update(data_dir, |s| s.refused = true);
            return Err(Failure::NoAccess);
        }
        other => other?,
    };
    update(data_dir, |s| s.refused = false);
    let mut report = Report::default();
    if firmware.is_empty() {
        return Ok(report);
    }
    let ours: Vec<(u64, String)> = platforms(net, server, token, systems)?.into_iter().filter(|(_, s)| only.is_none_or(|o| o == s)).collect();
    // One file per place: two platforms that are one system here, or a name twice, come once (the better one, `rank`; the
    // first of equals).
    let mut wanted: Vec<(&Firmware, Option<PathBuf>)> = Vec::new();
    for fw in firmware.iter().filter(|f| ours.iter().any(|(id, _)| *id == f.platform_id)) {
        let rel = place_of(fw);
        let key = rel.as_ref().map(|r| r.to_string_lossy().to_lowercase());
        if let Some(there) = wanted.iter_mut().find(|(_, r)| key.is_some() && r.as_ref().map(|r| r.to_string_lossy().to_lowercase()) == key) {
            if rank(fw) > rank(there.0) {
                *there = (fw, rel);
            }
            continue;
        }
        wanted.push((fw, rel));
    }
    let total = wanted.len();
    for (i, (fw, rel)) in wanted.into_iter().enumerate() {
        progress(i, total);
        let Some(rel) = rel else {
            println!("romm: bios {:?} left out: not a plain file name", fw.name);
            report.unsafe_names += 1;
            continue;
        };
        if on_card(&rel, bios_dirs) {
            report.already += 1;
            continue;
        }
        match fetch_one(net, server, token, fw, target, &rel, stop) {
            Ok(true) => {
                println!("romm: bios {} downloaded", rel.display());
                report.downloaded.push(rel);
            }
            Ok(false) => report.already += 1,
            Err(f @ (Failure::Unreachable | Failure::NoTool | Failure::UnknownName | Failure::Untrusted | Failure::SignedOut | Failure::Stopped | Failure::NoRoom(_) | Failure::CantWrite)) => {
                println!("romm: bios {} not downloaded: {f:?}", rel.display());
                return Err(f);
            }
            Err(Failure::NoAccess) => {
                update(data_dir, |s| s.refused = true);
                return Err(Failure::NoAccess);
            }
            Err(f) => {
                println!("romm: bios {} not downloaded: {f:?}", rel.display());
                report.failed += 1;
            }
        }
    }
    progress(total, total);
    Ok(report)
}

/// After the first download of a game of `system`: its BIOS files, once per system and pairing. Nothing when this pairing
/// was refused them; a run that ended early (offline) asks again next time.
#[allow(clippy::too_many_arguments)]
pub fn after_first_download(net: &dyn Net, server: &str, token: &str, data_dir: &Path, systems: &[crate::library::SysInfo], system: &str, bios_dirs: &[PathBuf], stop: &AtomicBool) -> Option<Result<Report, Failure>> {
    let s = state(data_dir);
    if s.refused || s.checked.iter().any(|c| c == system) {
        return None;
    }
    let result = fetch_missing(net, server, token, data_dir, systems, Some(system), bios_dirs, stop, &|_, _| {});
    if result.is_ok() {
        update(data_dir, |s| {
            if !s.checked.iter().any(|c| c == system) {
                s.checked.push(system.to_string());
            }
        });
    }
    Some(result)
}

/// The page's line for a run's end.
pub fn words(result: &Result<Report, Failure>) -> Vec<String> {
    let r = match result {
        Ok(r) => r,
        Err(Failure::NoAccess) => return vec![REFUSED.into()],
        Err(Failure::NoRoom(need)) => return vec![format!("Not enough free space for the BIOS files: {} more needed.", crate::storage_space::size(*need))],
        Err(Failure::Broke | Failure::WrongSize | Failure::Gone) => return vec!["A BIOS file didn't download. Try again later.".into()],
        Err(f) => return vec![f.words()],
    };
    let mut out = Vec::new();
    match (r.downloaded.len(), r.offered()) {
        (_, 0) => out.push("RomM has no BIOS files for the systems this Pocket plays.".into()),
        (0, _) if r.failed == 0 => out.push("All BIOS files are already on this Pocket.".into()),
        (0, _) => {}
        (1, _) => out.push("1 BIOS file downloaded.".into()),
        (n, _) => out.push(format!("{n} BIOS files downloaded.")),
    }
    match r.failed {
        0 => {}
        1 => out.push("1 BIOS file couldn't be downloaded. Try again later.".into()),
        n => out.push(format!("{n} BIOS files couldn't be downloaded. Try again later.")),
    }
    out
}

/// What the page says when RomM refused this pairing its BIOS files.
pub const REFUSED: &str = "This pairing can't download BIOS files. Pair again by QR code to allow it.";

#[cfg(test)]
#[path = "romm_bios_tests.rs"]
mod tests;
