//! Save care for the built-in player. Exports are complete generations in
//! Save Exports/<system>/<game>/<date time>. A manifest binds both roles,
//! their presence, hashes and sizes, the game on this card and the core build.
//! Names and checksums detect mixups and damage. They do not prove authorship.
//!
//! Restore first exports the active pair. Restore and ordinary player writes
//! then stage both replay images under the session lock. A synced journal keeps
//! all readers out until both target changes and their directory are durable.
//! Recovery resolves the private paths again and installs only a whole verified
//! generation. If both images are damaged the game stays blocked.
//! RetroArch slots and automatic states are outside these directories.

use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use sha2::Digest;

use crate::core::resolver::Resolver;
use crate::core::saves;

/// The folder on the card the exports go to, beside `Roms` and `Saves`.
pub const EXPORT_DIR: &str = "Save Exports";
/// The journal of a restore under way, in the app's data.
const JOURNAL: &str = "restore-journal.json";
/// Read and hashed in pieces of this size: a save never sits in memory whole.
const PIECE: usize = 64 << 10;
/// Game files up to this size get the full CRC-32 a restore checks (larger discs: export only).
pub const FULL_CRC_MAX: u64 = 64 << 20;
/// At most this many generations are listed (newest first).
pub const LIST_MAX: usize = 32;

/// Where a copy of a save came from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Origin {
    /// `.bak`: the player's very first copy, made before it first wrote this save.
    PlayerFirst,
    /// `.bak-last`: the save as the player's last session found it.
    PlayerLast,
    /// `.bak-<time>-<pid>-<n>`: an extra copy the player kept when the usual names were taken.
    PlayerExtra,
    /// `.romm-local.bak`: this card's save as it was before a RomM download replaced it.
    BeforeRomm,
    /// `.romm.bak`: the save RomM sent last.
    FromRomm,
}

impl Origin {
    pub fn label(self) -> &'static str {
        match self {
            Origin::PlayerFirst => "First copy, before the player saved",
            Origin::PlayerLast => "Copy from the last player session",
            Origin::PlayerExtra => "Extra copy kept by the player",
            Origin::BeforeRomm => "Your save before a RomM download",
            Origin::FromRomm => "Last save from RomM",
        }
    }

    fn of_suffix(suffix: &str) -> Option<Origin> {
        Some(match suffix {
            ".bak" => Origin::PlayerFirst,
            ".bak-last" => Origin::PlayerLast,
            ".romm-local.bak" => Origin::BeforeRomm,
            ".romm.bak" => Origin::FromRomm,
            s if s.starts_with(".bak-") && s[5..].chars().all(|c| c.is_ascii_digit() || c == '-') => Origin::PlayerExtra,
            _ => return None,
        })
    }
}

/// A file and, when it is there, its size and modification time (seconds since 1970).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FileInfo {
    pub path: PathBuf,
    pub there: Option<(u64, u64)>,
}

impl FileInfo {
    fn of(path: PathBuf) -> FileInfo {
        let there = std::fs::symlink_metadata(&path).ok().filter(|m| m.is_file()).map(|m| (m.len(), m.modified().ok().map_or(0, secs)));
        FileInfo { path, there }
    }
}

/// One copy beside the save or the clock file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Copy {
    pub origin: Origin,
    /// True for a copy of the clock file (`.rtc…`), false for the save.
    pub clock: bool,
    pub file: FileInfo,
}

/// What the card holds for one game.
#[derive(Clone, Debug)]
pub struct Overview {
    pub shared: bool,
    pub srm: FileInfo,
    pub rtc: FileInfo,
    pub copies: Vec<Copy>,
    /// RetroArch's own resume point is there: RetroArch may load it over a restored save.
    pub retroarch_resume: bool,
}

/// The manifest of one export generation.
#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Manifest {
    pub schema: u32,
    pub app: String,
    /// Why it was written: "export" or "before restore".
    pub reason: String,
    pub made_at: u64,
    pub system: String,
    /// The game file's path on the card, from the card's root ("Roms/GBA/Golden Sun.gba").
    pub rom: String,
    pub rom_size: u64,
    /// CRC-32 of the whole game file, read in pieces; None for a file larger than [`FULL_CRC_MAX`].
    pub rom_crc32: Option<u32>,
    pub rom_sha256: Option<String>,
    pub core_sha256: String,
    /// The core's library folder name ("gpSP") and its file ("gpsp_libretro.so").
    pub core_library: String,
    pub core_file: String,
    pub files: Vec<ManifestFile>,
    pub rtc_missing: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct ManifestFile {
    /// "srm" or "rtc".
    pub role: String,
    /// Its name in the generation (the save's own name, "Golden Sun.srm").
    pub name: String,
    pub size: u64,
    pub sha256: String,
}

/// One generation in the export folder, and whether it checks out.
#[derive(Clone, Debug)]
pub struct Generation {
    pub dir: PathBuf,
    pub manifest: Option<Manifest>,
    /// Ok: the manifest reads and every file has its size and hash. Err: why not (shown, never restored).
    pub verified: Result<(), String>,
}

fn secs(t: std::time::SystemTime) -> u64 {
    t.duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn now_secs() -> u64 {
    secs(std::time::SystemTime::now())
}

/// "2026-12-11 223015" for the folder of a generation (UTC; the card's own clock may be wrong anyway).
pub fn stamp(t: u64) -> String {
    let days = (t / 86_400) as i64;
    let rem = t % 86_400;
    // Days since 1970 to a civil date (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} {:02}{:02}{:02}", rem / 3600, rem % 3600 / 60, rem % 60)
}

/// The folder of a game's exports: `<card>/Save Exports/<system>/<the game's file name without extension>`.
pub fn export_root(sd: &Path, system: &str, rom: &Path) -> PathBuf {
    let stem = rom.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    sd.join(EXPORT_DIR).join(saves::sanitize(system, "system")).join(saves::sanitize(&stem, "game"))
}

/// What the card holds for a game, or why it is unclear (no answer is then better than a wrong one).
pub fn overview(resolver: &Resolver, system: &str, rom: &Path) -> Result<Overview, String> {
    let data = &resolver.data;
    let _lock = lock(&resolver.sd, data)?;
    if pending(data) { return Err("Save recovery pending".into()); }
    let (core, library) = resolver.library(system, rom)?;
    let paths = resolver.resolve(rom, &library)?;
    let (srm, rtc) = (FileInfo::of(paths.srm()), FileInfo::of(paths.rtc()));
    let mut copies = Vec::new();
    for (clock, base) in [(false, paths.srm()), (true, paths.rtc())] {
        let name = base.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let Ok(rd) = std::fs::read_dir(&paths.saves) else { continue };
        let mut found: Vec<Copy> = rd
            .flatten()
            .filter_map(|e| {
                let n = e.file_name().to_string_lossy().into_owned();
                let suffix = n.strip_prefix(&name)?;
                let origin = Origin::of_suffix(suffix)?;
                Some(Copy { origin, clock, file: FileInfo::of(e.path()) })
            })
            .filter(|c| c.file.there.is_some())
            .collect();
        found.sort_by_key(|c| (c.origin as u8, std::cmp::Reverse(c.file.there.map_or(0, |t| t.1))));
        copies.extend(found);
    }
    let retroarch_resume = paths.auto().is_file();
    let shared = shared_save(&paths, &core)?.is_some();
    Ok(Overview { srm, rtc, copies, retroarch_resume, shared })
}

/// Copies `from` to `to` (a new file) in pieces, synced; its size and SHA-256.
fn copy_hashed(from: &Path, to: &Path) -> std::io::Result<(u64, String)> {
    let m = std::fs::symlink_metadata(from)?;
    if !m.is_file() || m.len() > saves::MAX_SAVE_FILE {
        return Err(std::io::Error::other(format!("{} is not a battery save", from.display())));
    }
    let mut src = saves::open_plain(from)?;
    let mut dst = std::fs::OpenOptions::new().write(true).create_new(true).open(to)?;
    let (n, hash) = pump(&mut src, Some(&mut dst))?;
    dst.sync_all()?;
    Ok((n, hash))
}

/// Reads `src` to its end in pieces (optionally writing each piece to `dst`): the bytes read and their SHA-256.
fn pump(src: &mut impl Read, mut dst: Option<&mut std::fs::File>) -> std::io::Result<(u64, String)> {
    let mut buf = vec![0u8; PIECE];
    let mut h = sha2::Sha256::new();
    let mut n = 0u64;
    loop {
        let got = src.read(&mut buf)?;
        if got == 0 {
            break;
        }
        h.update(&buf[..got]);
        if let Some(d) = dst.as_deref_mut() {
            d.write_all(&buf[..got])?;
        }
        n += got as u64;
        if n > saves::MAX_SAVE_FILE {
            return Err(std::io::Error::other("grew past the size of a battery save"));
        }
    }
    Ok((n, hex(&h.finalize())))
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// The SHA-256 and size of a file, read in pieces.
fn hash_file(path: &Path) -> std::io::Result<(u64, String)> {
    let m = std::fs::symlink_metadata(path)?;
    if !m.is_file() {
        return Err(std::io::Error::other("not a file"));
    }
    pump(&mut saves::open_plain(path)?, None)
}

fn present(path: &Path) -> Result<bool, String> {
    match std::fs::symlink_metadata(path) {
        Ok(m) if m.is_file() && m.len() <= saves::MAX_SAVE_FILE => Ok(true),
        Ok(_) => Err("Invalid save file".into()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(false),
        Err(e) => Err(io(e)),
    }
}

/// The game's path from the card's root, with `/` between its parts.
fn rom_on_card(sd: &Path, rom: &Path) -> Result<String, String> {
    let rel = rom.strip_prefix(sd).map_err(|_| "The game is not on this card".to_string())?;
    Ok(rel.iter().map(|p| p.to_string_lossy()).collect::<Vec<_>>().join("/"))
}

/// Writes a new generation of the game's save and clock file. `reason`: "export" or "before restore". Nothing to copy
/// (no save and no clock file) is an error; a clock file without a save is copied as it is.
pub fn export(sd: &Path, resolver: &Resolver, system: &str, rom: &Path, reason: &str) -> Result<Generation, String> {
    let _lock = ready(sd, &resolver.data)?;
    export_locked(sd, resolver, system, rom, reason)
}

fn export_locked(sd: &Path, resolver: &Resolver, system: &str, rom: &Path, reason: &str) -> Result<Generation, String> {
    let (core_file, library) = resolver.library(system, rom)?;
    let paths = resolver.resolve(rom, &library)?;
    let (srm, rtc) = (paths.srm(), paths.rtc());
    let active = pair(&[srm.clone(), rtc.clone()])?;
    if active == [None, None] {
        return Err("No battery save for this game yet".into());
    }
    let core_sha256 = crate::core_rewind::rom_fingerprint(&core_file).map_err(io)?.1;
    let (rom_size, rom_crc32, rom_sha256) = match crate::core_rewind::fingerprint(rom) {
        Ok((n, crc, sha)) => (n, Some(crc), Some(sha)),
        Err(_) => (saves::open_plain(rom).and_then(|f| f.metadata()).map_err(io)?.len(), None, None),
    };
    let root = export_root(sd, system, rom);
    directory(sd, &root, true)?;
    let made_at = now_secs();
    let base = stamp(made_at);
    let name = (0..100)
        .map(|n| if n == 0 { base.clone() } else { format!("{base}-{n}") })
        .find(|n| saves::vacant(&root.join(n)) && saves::vacant(&root.join(format!("{n}.part"))))
        .ok_or("No free name for the copy")?;
    let part = root.join(format!("{name}.part"));
    std::fs::create_dir(&part).map_err(|e| format!("{}: {e}", part.display()))?;
    let done = (|| -> Result<Manifest, String> {
        let mut files = Vec::new();
        for ((role, from), want) in [("srm", &srm), ("rtc", &rtc)].into_iter().zip(&active) {
            let Some(want) = want else { continue };
            let file_name = from.file_name().map(|n| n.to_string_lossy().into_owned()).ok_or("Unclear save name")?;
            let (size, sha256) = copy_hashed(from, &part.join(&file_name)).map_err(|e| format!("{}: {e}", from.display()))?;
            if &(size, sha256.clone()) != want { return Err("The save changed".into()); }
            files.push(ManifestFile { role: role.into(), name: file_name, size, sha256 });
        }
        let core_file = crate::core_registry::normalize_core_name(&core_file.to_string_lossy());
        let m = Manifest {
            schema: 2,
            rom_sha256,
            core_sha256,
            app: format!("pocket-ui mini {}", env!("CARGO_PKG_VERSION")),
            reason: reason.into(),
            made_at,
            system: system.into(),
            rom: rom_on_card(sd, rom)?,
            rom_size,
            rom_crc32,
            core_library: library.clone(),
            core_file,
            rtc_missing: !files.iter().any(|f| f.role == "rtc"),
            files,
        };
        let json = serde_json::to_vec_pretty(&m).map_err(|e| e.to_string())?;
        saves::write_atomic(&part.join("manifest.json"), &json).map_err(|e| e.to_string())?;
        Ok(m)
    })();
    let m = match done {
        Ok(m) => m,
        Err(e) => {
            let _ = std::fs::remove_dir_all(&part);
            return Err(e);
        }
    };
    let dir = root.join(&name);
    fault("export-rename")?;
    std::fs::rename(&part, &dir).map_err(|e| {
        let _ = std::fs::remove_dir_all(&part);
        e.to_string()
    })?;
    fault("export-sync")?;
    saves::sync_dir(&root).map_err(io)?;
    crate::log(&format!("save care: exported {} to {}", rom.display(), dir.display()));
    Ok(Generation { dir, manifest: Some(m), verified: Ok(()) })
}

/// Reads and checks one generation folder.
pub fn read_generation(dir: &Path) -> Generation {
    let m = directory(Path::new("/"), dir, false).and_then(|_| saves::read_bounded(&dir.join("manifest.json"), 64 << 10).map_err(io))
        .map_err(|e| format!("No readable manifest ({e})"))
        .and_then(|b| serde_json::from_slice::<Manifest>(&b).map_err(|e| format!("The manifest does not read ({e})")));
    let (manifest, verified) = match m {
        Err(e) => (None, Err(e)),
        Ok(m) => {
            let v = verify(dir, &m);
            (Some(m), v)
        }
    };
    Generation { dir: dir.to_path_buf(), manifest, verified }
}

fn verify(dir: &Path, m: &Manifest) -> Result<(), String> {
    if m.schema != 2 {
        return Err(format!("Unsupported copy format (schema {})", m.schema));
    }
    if !m.files.iter().any(|f| f.role == "srm") && !m.files.iter().any(|f| f.role == "rtc") {
        return Err("The copy has no files".into());
    }
    if m.rtc_missing == m.files.iter().any(|f| f.role == "rtc") {
        return Err("The manifest contradicts itself".into());
    }
    let stem = Path::new(&m.rom).file_stem().and_then(|s| s.to_str()).ok_or("Missing game name")?;
    for f in &m.files {
        if m.files.iter().filter(|v| v.role == f.role).count() != 1 || f.name != format!("{stem}.{}", f.role) {
            return Err("Invalid save role or filename".into());
        }
        if !matches!(f.role.as_str(), "srm" | "rtc") || saves::sanitize(&f.name, "") != f.name {
            return Err(format!("Unexpected file {}", f.name));
        }
        let (size, sha) = hash_file(&dir.join(&f.name)).map_err(|e| format!("{} is missing or unreadable ({e})", f.name))?;
        if size != f.size || sha != f.sha256 {
            return Err(format!("{} changed since the copy was made", f.name));
        }
    }
    Ok(())
}

/// The game's generations, newest first, each checked.
pub fn list(sd: &Path, system: &str, rom: &Path) -> Vec<Generation> {
    let root = export_root(sd, system, rom);
    if directory(sd, &root, false).is_err() { return Vec::new(); }
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(&root)
        .map(|rd| {
            rd.flatten()
                .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
                .map(|e| e.path())
                .filter(|p| !p.extension().is_some_and(|x| x == "part"))
                .collect()
        })
        .unwrap_or_default();
    dirs.sort();
    dirs.reverse();
    dirs.truncate(LIST_MAX);
    dirs.iter().map(|d| read_generation(d)).collect()
}

/// A journal has no write paths. Reconstruct them from the mounted card and
/// the original game, core and profile key. Both replay images have fixed names below data.
type Pair = [Option<(u64, String)>; 2];

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Journal {
    schema: u32,
    rom: PathBuf,
    library: String,
    binding: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    profile: Option<PathBuf>,
    restore: Option<(String, String, String)>,
    before: Pair,
    after: Pair,
}

#[cfg(test)]
thread_local! {
    pub static STOP: std::cell::Cell<Option<&'static str>> = const { std::cell::Cell::new(None) };
}

fn fault(_step: &str) -> Result<(), String> {
    #[cfg(test)]
    if STOP.with(|s| s.get() == Some(_step)) {
        STOP.with(|s| s.set(None));
        return Err(format!("Interrupted at {_step}"));
    }
    Ok(())
}

fn io(e: std::io::Error) -> String { e.to_string() }

/// Existing components must be real directories, including the card itself.
/// Only normal, relative components below the trusted root can be created.
pub fn directory(sd: &Path, dir: &Path, create: bool) -> Result<(), String> {
    let bad = "Unsafe card folder";
    if !sd.is_absolute() || sd.canonicalize().map_err(io)? != sd {
        return Err(bad.into());
    }
    let mut at = sd.to_owned();
    for component in dir.strip_prefix(sd).map_err(|_| bad)?.components() {
        let std::path::Component::Normal(name) = component else { return Err(bad.into()) };
        let next = at.join(name);
        if saves::vacant(&next) {
            if create {
                match std::fs::create_dir(&next) {
                    Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(io(e)),
                    _ => {}
                }
            } else {
                at = next;
                continue;
            }
        }
        if !std::fs::symlink_metadata(&next).map_err(io)?.is_dir() || next.canonicalize().map_err(io)? != next {
            return Err(bad.into());
        }
        if create {
            fault("parent-sync")?;
            saves::sync_dir(&at).map_err(io)?;
        }
        at = next;
    }
    Ok(())
}

pub fn pending(data: &Path) -> bool {
    !saves::vacant(&data.join(JOURNAL))
}

pub fn on_card(sd: &Path, data: &Path) -> bool {
    data != sd && data.strip_prefix(sd).is_ok_and(|rel| rel.components().all(|c| matches!(c, std::path::Component::Normal(_))))
}

pub fn lock(sd: &Path, data: &Path) -> Result<saves::FlockGuard, String> {
    if !on_card(sd, data) { return Err("Move POCKET_MINI_DATA onto the SD card".into()); }
    directory(sd, data, true)?;
    saves::lock_exclusive(&data.join("player.lock")).map_err(|_| "A game or sync is running. Try again later".into())
}

pub fn ready(sd: &Path, data: &Path) -> Result<saves::FlockGuard, String> {
    let lock = lock(sd, data)?;
    recover_locked(sd, data)?;
    Ok(lock)
}

pub fn recover(sd: &Path, data: &Path) -> Result<Option<&'static str>, String> {
    let _lock = lock(sd, data)?;
    recover_locked(sd, data)
}

fn pair(files: &[PathBuf; 2]) -> Result<Pair, String> {
    let mut result = [None, None];
    for (out, path) in result.iter_mut().zip(files) {
        if present(path)? { *out = Some(hash_file(path).map_err(io)?); }
    }
    Ok(result)
}

fn image(data: &Path, side: &str, i: usize) -> PathBuf {
    data.join(format!("pair-{side}-{i}.bin"))
}

fn binding(paths: &saves::Paths) -> String {
    hex(&sha2::Sha256::digest(paths.saves.as_os_str().as_encoded_bytes()))
}

pub fn recover_locked(sd: &Path, data: &Path) -> Result<Option<&'static str>, String> {
    if !pending(data) { return Ok(None); }
    let bytes = saves::read_bounded(&data.join(JOURNAL), 64 << 10).map_err(io)?;
    let (j, checksum): (Journal, String) = serde_json::from_slice(&bytes).map_err(|_| "Unrecognized save journal. Games must wait")?;
    if !matches!((j.schema, &j.profile), (2, None) | (3, Some(_))) || checksum != hex(&sha2::Sha256::digest(serde_json::to_vec(&j).map_err(|e| e.to_string())?))
        || j.after == [None, None] || j.rom.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
        return Err("Invalid save journal".into());
    }
    let rom = sd.join(&j.rom);
    let paths = match &j.profile {
        Some(profile) => crate::core::resolver::private_paths(sd, data, &j.rom, &j.library, profile)?,
        None => {
            // Older journals have no profile field. Only a reconstructed
            // profile whose private hash matches the original may be used.
            if j.library.is_empty() || saves::sanitize(&j.library, "") != j.library { return Err("Invalid library".into()); }
            let cfg = saves::RaSaveCfg::read(sd, &j.library, &rom);
            let default = saves::Paths::new(&crate::knows::saves_root(sd), &j.library, &rom);
            let (configured, _) = saves::Paths::configured(sd, &j.library, &rom, cfg);
            [configured, default].into_iter().find_map(|p| {
                let profile = p.saves.strip_prefix(sd).ok()?;
                let paths = crate::core::resolver::private_paths(sd, data, &j.rom, &j.library, profile).ok()?;
                (binding(&paths) == j.binding).then_some(paths)
            }).ok_or("Unknown previous profile")?
        }
    };
    if binding(&paths) != j.binding { return Err("Save profile changed".into()); }
    // Only a positive match authorizes finishing a restore. Even a failed
    // fingerprint can safely fall back to the original, bound private pair.
    let rollback = j.restore.as_ref().is_some_and(|(system, game, build)| {
        let current = Resolver::focused(sd, data, true, &[&rom]).and_then(|r| {
            let (file, library) = r.library(system, &rom)?;
            Ok((file, r.resolve(&rom, &library)?))
        });
        !current.is_ok_and(|(file, now)| {
            now.saves == paths.saves
                && crate::core_rewind::rom_fingerprint(&file).is_ok_and(|(_, sha)| &sha == build)
                && crate::core_rewind::rom_fingerprint(&rom).is_ok_and(|(_, sha)| &sha == game)
        })
    });
    let active = pair(&[paths.srm(), paths.rtc()])?;
    for i in 0..2 {
        if active[i] != j.before[i] && active[i] != j.after[i] {
            return Err("Save changed during recovery".into());
        }
    }
    saves::sync_dir(data).map_err(io)?;
    // Only the staging phase may fall back. Once a rename begins, any
    // error must leave the journal in place for another verified replay.
    if !rollback && valid_image(data, "new", &j.after) && prepare(data, &paths, "new", &j.after, &active).is_ok() {
        install(data, &paths, &j.after, &active)?;
        return Ok(Some("finished"));
    }
    prepare(data, &paths, "old", &j.before, &active)?;
    install(data, &paths, &j.before, &active)?;
    Ok(Some("rolled back"))
}

fn valid_image(data: &Path, side: &str, expected: &Pair) -> bool {
    expected.iter().enumerate().all(|(i, want)| match want {
        None => true,
        Some(want) => hash_file(&image(data, side, i)).as_ref().ok() == Some(want),
    })
}

/// Shared slots and old mini scenes are notices only. Never pass their
/// bytes to a core or include them in a battery transaction.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Battery { Copy, Incompatible, Absent }

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub struct SavePrompt {
    pub battery: Battery,
    pub slots: bool,
    pub scene: bool,
}

#[derive(PartialEq, Eq)]
pub struct Shared {
    core: PathBuf,
    files: [PathBuf; 2],
    hashes: Pair,
    same_core: bool,
    slots: bool,
    scene: bool,
}

/// The old manifest names one generation for the entire card. Read only
/// its identity and numeric file key, never a path supplied by the manifest.
fn legacy_scene(ctx: &saves::Private) -> bool {
    #[derive(serde::Deserialize)]
    struct Identity { rom_path: PathBuf }
    #[derive(serde::Deserialize)]
    struct Scene { identity: Identity, generation: u64, writer: u32 }

    let dir = ctx.data.join("resume");
    if !std::fs::symlink_metadata(&dir).is_ok_and(|m| m.is_dir()) { return false; }
    let Ok(bytes) = saves::read_bounded(&dir.join("auto.json"), 64 << 10) else { return false };
    let Ok(meta) = serde_json::from_slice::<Scene>(&bytes) else { return false };
    let file = dir.join(format!("auto-{}-{}.state", meta.generation, meta.writer));
    meta.identity.rom_path == ctx.sd.join(&ctx.rom) && std::fs::symlink_metadata(file).is_ok_and(|m| m.is_file())
}

fn shared_slots(sd: &Path, dir: &Path, stem: &str) -> Result<bool, String> {
    directory(sd, dir, false)?;
    if saves::vacant(dir) { return Ok(false); }
    let prefix = format!("{stem}.state").to_lowercase();
    for entry in std::fs::read_dir(dir).map_err(io)? {
        let entry = entry.map_err(io)?;
        let name = entry.file_name().to_string_lossy().to_lowercase();
        let Some(suffix) = name.strip_prefix(&prefix) else { continue };
        if (suffix == ".auto" || suffix.bytes().all(|c| c.is_ascii_digit())) && entry.file_type().map_err(io)?.is_file() {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Written in the game's private battery folder when the player chose to start fresh in mini over a battery save
/// mini cannot copy (another core's or another size). From then on this game's save in mini is its own one: the
/// card's files are never read for it again and the question is never asked again.
///
/// A save from another core is never copied, even a raw `.srm` of the same size (Supafaust and snes9x both write
/// plain SNES SRAM): a core may keep chip or clock bytes in another order, and a save that loads wrong can corrupt
/// the progress the player copies back later. Starting fresh is always safe; copying is only offered for the same core.
pub const FRESH_START: &str = "fresh-start";

pub fn shared_save(paths: &saves::Paths, core: &Path) -> Result<Option<Shared>, String> {
    let ctx = paths.private.as_ref().ok_or("Missing private paths")?;
    if !saves::vacant(&paths.srm()) { return Ok(None); }
    if std::fs::symlink_metadata(paths.saves.join(FRESH_START)).is_ok_and(|m| m.is_file()) { return Ok(None); }
    let primary = ctx.sd.join(&ctx.profile);
    let rom = ctx.sd.join(&ctx.rom);
    let launcher = crate::core_registry::save_cores(&ctx.sd, &rom)?;
    // Inspect each candidate's own overrides. An unsorted directory never
    // identifies its writer, even if only one file has the expected size.
    let mut others = Vec::new();
    let mut same_core = paths.profile_by_core;
    let mut unresolved = false;
    for file in &launcher.files {
        let Ok(lib) = crate::core::resolver::library_for(&ctx.data, file) else {
            unresolved = true;
            same_core = false;
            continue;
        };
        if lib == ctx.library {
            same_core = launcher.exact && file == core;
            continue;
        }
        let cfg = saves::RaSaveCfg::read(&ctx.sd, &lib, &rom);
        if cfg.invalid { return Err("Invalid launcher save configuration".into()); }
        let (other, _) = saves::Paths::configured(&ctx.sd, &lib, &rom, cfg);
        if other.saves.to_string_lossy().to_lowercase() == primary.to_string_lossy().to_lowercase() {
            same_core = false;
        }
        others.push(other);
    }
    let read = |dir: &Path| -> Result<_, String> {
        directory(&ctx.sd, dir, false)?;
        let files = ["srm", "rtc"].map(|ext| dir.join(format!("{}.{ext}", paths.stem)));
        let hashes = pair(&files)?;
        Ok((files, hashes))
    };
    let (mut files, mut hashes) = read(&primary)?;
    for other in &others {
        if hashes != [None, None] { break; }
        if other.saves != primary {
            (files, hashes) = read(&other.saves)?;
            same_core = false;
        }
    }
    if !saves::vacant(&paths.rtc()) {
        if hashes[0].is_some() { return Err("Private clock already exists".into()); }
        return Ok(None);
    }
    if hashes == [None, None] && paths.saves.join("states-acknowledged").is_file() { return Ok(None); }
    let states = ctx.auto.parent().ok_or("Missing state folder")?;
    let mut slots = shared_slots(&ctx.sd, states, &paths.stem)?;
    for other in others {
        if !slots && other.states != states {
            slots = shared_slots(&ctx.sd, &other.states, &paths.stem)?;
        }
    }
    let scene = legacy_scene(ctx);
    if hashes == [None, None] && !slots && !scene {
        if unresolved && launcher.files.len() > 1 { return Err("Unknown launcher state folder".into()); }
        return Ok(None);
    }
    Ok(Some(Shared { core: core.into(), files, hashes, same_core, slots, scene }))
}

impl Shared {
    pub fn prompt(&self, core: &mut crate::core::host::Core) -> SavePrompt {
        use crate::core::host::{MEMORY_RTC, MEMORY_SAVE_RAM};
        let battery = if self.hashes == [None, None] {
            Battery::Absent
        } else if self.same_core && self.hashes.iter().zip([MEMORY_SAVE_RAM, MEMORY_RTC]).all(|(hash, id)| {
            hash.as_ref().is_none_or(|(size, _)| core.memory(id).is_some_and(|mem| mem.len() as u64 == *size))
        }) {
            Battery::Copy
        } else {
            Battery::Incompatible
        };
        SavePrompt { battery, slots: self.slots, scene: self.scene }
    }

    pub fn import(&self, paths: &saves::Paths) -> Result<(), String> {
        if !self.same_core || self.hashes == [None, None] { return Err("No compatible save".into()); }
        let inputs = [0, 1].map(|i| self.hashes[i].as_ref().map(|hash| Input::Shared(&self.files[i], hash)));
        commit_checked(paths, inputs, None, Some(self))
    }
}

/// A file is hashed as it is staged, never installed based on an earlier open.
pub enum Input<'a> {
    Bytes(&'a [u8]),
    Shared(&'a Path, &'a (u64, String)),
    Export(&'a Path, &'a ManifestFile),
}

pub fn commit_pair(paths: &saves::Paths, inputs: [Option<Input<'_>>; 2], restore: Option<(String, String, String)>) -> Result<(), String> {
    commit_checked(paths, inputs, restore, None)
}

fn commit_checked(paths: &saves::Paths, inputs: [Option<Input<'_>>; 2], restore: Option<(String, String, String)>, shared: Option<&Shared>) -> Result<(), String> {
    let ctx = paths.private.as_ref().ok_or("No private save folder")?;
    let data = &ctx.data;
    let sd = &ctx.sd;
    directory(sd, &paths.saves, true)?;
    if pending(data) { return Err("Save recovery pending".into()); }
    saves::sync_dir(data).map_err(io)?;
    let targets = [paths.srm(), paths.rtc()];
    let before = pair(&targets)?;
    if shared.is_some() && before != [None, None] { return Err("Private save already exists".into()); }
    let mut after = [None, None];
    for (i, input) in inputs.into_iter().enumerate() {
        if let Some(old) = &before[i] {
            stage_copy(&targets[i], &image(data, "old", i), old)?;
        }
        let dst = image(data, "new", i);
        present(&dst)?;
        after[i] = match input {
            None => None,
            Some(Input::Bytes(bytes)) => {
                if bytes.len() as u64 > saves::MAX_SAVE_FILE { return Err("Save too large".into()); }
                saves::write_atomic(&dst, bytes).map_err(io)?;
                Some((bytes.len() as u64, hex(&sha2::Sha256::digest(bytes))))
            }
            Some(Input::Shared(src, want)) => {
                stage_copy(src, &dst, want)?;
                Some(want.clone())
            }
            Some(Input::Export(dir, f)) => {
                let want = (f.size, f.sha256.clone());
                stage_copy(&dir.join(&f.name), &dst, &want)?;
                Some(want)
            }
        };
    }
    if after == [None, None] || !valid_image(data, "new", &after) || pair(&targets)? != before {
        return Err("Invalid or changed save pair".into());
    }
    if let Some(source) = shared {
        if shared_save(paths, &source.core)?.as_ref() != Some(source) || after != source.hashes {
            return Err("Shared save changed".into());
        }
    }
    let j = Journal { schema: 3, profile: Some(ctx.profile.clone()), restore, rom: ctx.rom.clone(), library: ctx.library.clone(), binding: binding(paths), before, after };
    let checksum = hex(&sha2::Sha256::digest(serde_json::to_vec(&j).map_err(|e| e.to_string())?));
    let bytes = serde_json::to_vec(&(&j, checksum)).map_err(|e| e.to_string())?;
    fault("journal")?;
    saves::write_atomic(&data.join(JOURNAL), &bytes).map_err(io)?;
    prepare(data, paths, "new", &j.after, &j.before)?;
    install(data, paths, &j.after, &j.before)
}

fn stage_copy(src: &Path, dst: &Path, want: &(u64, String)) -> Result<(), String> {
    let dir = dst.parent().ok_or("No staging folder")?;
    present(dst)?;
    let (tmp, mut out) = saves::exclusive_temp(dir, dst).map_err(io)?;
    let result = (|| {
        let got = pump(&mut saves::open_plain(src).map_err(io)?, Some(&mut out)).map_err(io)?;
        if got != *want { return Err("Save changed while copying".into()); }
        out.sync_all().map_err(io)?;
        std::fs::rename(&tmp, dst).map_err(io)?;
        saves::sync_dir(dir).map_err(io)
    })();
    if result.is_err() { let _ = std::fs::remove_file(tmp); }
    result
}

fn prepare(data: &Path, paths: &saves::Paths, side: &str, expected: &Pair, active: &Pair) -> Result<(), String> {
    let targets = [paths.srm(), paths.rtc()];
    for (i, hash) in expected.iter().enumerate() {
        if active[i] == *hash { continue; }
        let Some(want) = hash else { continue };
        let stage = saves::with_suffix(&targets[i], ".install");
        if present(&stage)? && hash_file(&stage).map_err(io)? == *want { continue; }
        fault(["stage-srm", "stage-rtc"][i])?;
        let src = image(data, side, i);
        if side == "old" {
            // The old image is already durable. Moving it needs no second
            // copy on a full card. Replay also accepts it here or installed.
            if hash_file(&src).map_err(io)? != *want { return Err("Damaged rollback copy".into()); }
            std::fs::rename(src, &stage).map_err(io)?;
            saves::sync_dir(&paths.saves).map_err(io)?;
            saves::sync_dir(data).map_err(io)?;
        } else {
            stage_copy(&src, &stage, want)?;
        }
    }
    Ok(())
}

fn install(data: &Path, paths: &saves::Paths, expected: &Pair, active: &Pair) -> Result<(), String> {
    let targets = [paths.srm(), paths.rtc()];
    let staged = targets.each_ref().map(|p| saves::with_suffix(p, ".install"));
    if pair(&targets)? != *active { return Err("Save changed during install".into()); }
    for i in 0..2 {
        if active[i] == expected[i] {
            if present(&staged[i])? { std::fs::remove_file(&staged[i]).map_err(io)?; }
            continue;
        }
        if expected[i].is_some() {
            fault(["rename-srm", "rename-rtc"][i])?;
            std::fs::rename(&staged[i], &targets[i]).map_err(io)?;
        } else if present(&targets[i])? {
            fault(["delete-srm", "delete-rtc"][i])?;
            std::fs::remove_file(&targets[i]).map_err(io)?;
        }
    }
    fault("target-sync")?;
    saves::sync_dir(&paths.saves).map_err(io)?;
    if pair(&targets)? != *expected { return Err("Save verification failed".into()); }
    fault("unlink")?;
    std::fs::remove_file(data.join(JOURNAL)).map_err(io)?;
    fault("journal-sync")?;
    saves::sync_dir(data).map_err(io)
}

/// Why a restore cannot happen now, checked before anything is written.
pub struct Busy {
    /// RomM is reading, syncing or downloading.
    pub romm: bool,
}

/// Puts a verified generation back for this game; returns the safety copy of the pair it replaced (None: there was no
/// save). See the module's notes for every check.
pub fn restore(sd: &Path, data: &Path, resolver: &Resolver, system: &str, rom: &Path, gen: &Path, busy: Busy) -> Result<Option<PathBuf>, String> {
    if busy.romm {
        return Err("RomM is working. Try again when it is done".into());
    }
    let _lock = ready(sd, data)?;
    if data != resolver.data || gen.parent() != Some(export_root(sd, system, rom).as_path()) || gen.extension().is_some() {
        return Err("Not one of this game's copies".into());
    }
    directory(sd, gen, false)?;
    let g = read_generation(gen);
    g.verified.clone()?;
    let m = g.manifest.ok_or("No manifest")?;
    if m.system != system || m.rom != rom_on_card(sd, rom)? {
        return Err("The copy belongs to another game".into());
    }
    let (library_file, library) = resolver.library(system, rom)?;
    let paths = resolver.resolve(rom, &library)?;
    if m.core_library != library || m.core_file != crate::core_registry::normalize_core_name(&library_file.to_string_lossy()) {
        return Err("The copy was made with another core".into());
    }
    if crate::core_rewind::rom_fingerprint(&library_file).map_err(io)?.1 != m.core_sha256 {
        return Err("The core build changed".into());
    }
    let (size, crc, sha) = crate::core_rewind::fingerprint(rom).map_err(io)?;
    if size != m.rom_size || Some(crc) != m.rom_crc32 || Some(sha) != m.rom_sha256 {
        return Err("The game file changed since the copy was made".into());
    }
    // Room for the safety copy and the new pair, with some to spare.
    let (srm, rtc) = (paths.srm(), paths.rtc());
    let active = pair(&[srm.clone(), rtc.clone()])?;
    let old_size: u64 = active.iter().flatten().map(|v| v.0).sum();
    let need = 2 * (m.files.iter().map(|f| f.size).sum::<u64>() + old_size) + (256 << 10);
    let free = crate::system::free_bytes(&paths.saves).or_else(|| crate::system::free_bytes(sd)).unwrap_or(0);
    if free < need {
        return Err("Not enough room on the card".into());
    }
    let safety = if active != [None, None] {
        Some(export_locked(sd, resolver, system, rom, "before restore")?.dir)
    } else { None };
    let inputs = ["srm", "rtc"].map(|role| m.files.iter().find(|f| f.role == role).map(|f| Input::Export(gen, f)));
    commit_pair(&paths, inputs, Some((system.to_string(), m.rom_sha256.ok_or("Missing game digest")?, m.core_sha256)))?;
    Ok(safety)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A card with one GBA game played on gpSP: its save, clock file, a slot and RetroArch's resume point.
    struct Card {
        d: PathBuf,
        rom: PathBuf,
        data: PathBuf,
    }

    impl Card {
        fn new(name: &str) -> Card {
            static NEXT: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
            let seq = NEXT.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            let d = std::env::temp_dir().join(format!("mini-savecare-{name}-{}-{seq}", std::process::id()));
            let _ = std::fs::remove_dir_all(&d);
            let rom = d.join("Roms/GBA/Golden Sun.gba");
            for (p, b) in [
                (rom.clone(), b"GOLDEN SUN ROM".to_vec()),
                (d.join("RetroArch/.retroarch/cores/gpsp_libretro.so"), b"core".to_vec()),
                (d.join("Saves/CurrentProfile/states/gpSP/Golden Sun.state1"), b"SLOT".to_vec()),
                (d.join("Saves/CurrentProfile/states/gpSP/Golden Sun.state.auto"), b"RA-AUTO".to_vec()),
            ] {
                std::fs::create_dir_all(p.parent().unwrap()).unwrap();
                std::fs::write(p, b).unwrap();
            }
            let c = Card { data: d.join(".pocket-mini"), rom, d };
            std::fs::create_dir_all(c.save("srm").parent().unwrap()).unwrap();
            std::fs::write(c.save("srm"), b"SAVE-ONE").unwrap();
            std::fs::write(c.save("rtc"), b"CLOCK-ONE").unwrap();
            c
        }

        fn resolver(&self) -> Resolver {
            Resolver::new(&self.d, &self.data).unwrap()
        }

        fn save(&self, ext: &str) -> PathBuf {
            self.resolver().selected("gba", &self.rom).unwrap().srm().with_extension(ext)
        }

        fn read(&self, ext: &str) -> Option<Vec<u8>> {
            std::fs::read(self.save(ext)).ok()
        }

        /// Every file under the card but the export folder and the app's data, with its bytes.
        fn user_files(&self) -> Vec<(PathBuf, Vec<u8>)> {
            fn walk(dir: &Path, out: &mut Vec<(PathBuf, Vec<u8>)>, skip: &[PathBuf]) {
                for e in std::fs::read_dir(dir).unwrap().flatten() {
                    let p = e.path();
                    if skip.contains(&p) {
                        continue;
                    }
                    if p.is_dir() {
                        walk(&p, out, skip);
                    } else {
                        out.push((p.clone(), std::fs::read(&p).unwrap()));
                    }
                }
            }
            let mut v = Vec::new();
            walk(&self.d, &mut v, &[self.d.join(EXPORT_DIR), self.data.clone()]);
            v.sort();
            v
        }
    }

    impl Drop for Card {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.d);
        }
    }

    fn quiet() -> Busy {
        Busy { romm: false }
    }

    #[test]
    fn the_overview_names_each_copy_by_its_origin_and_never_pairs_them() {
        let c = Card::new("overview");
        for (ext, b) in [("srm.bak", "A"), ("srm.bak-last", "B"), ("srm.romm-local.bak", "C"), ("srm.romm.bak", "D"), ("rtc.bak", "E"), ("srm.bak-1700000000-42-0", "F"), ("srm.old", "G")] {
            std::fs::write(c.save(ext), b).unwrap();
        }
        let o = overview(&c.resolver(), "gba", &c.rom).unwrap();
        assert_eq!(o.srm.there.map(|t| t.0), Some(8));
        assert_eq!(o.rtc.there.map(|t| t.0), Some(9));
        assert!(o.retroarch_resume);
        let got: Vec<(Origin, bool)> = o.copies.iter().map(|c| (c.origin, c.clock)).collect();
        assert_eq!(
            got,
            [(Origin::PlayerFirst, false), (Origin::PlayerLast, false), (Origin::PlayerExtra, false), (Origin::BeforeRomm, false), (Origin::FromRomm, false), (Origin::PlayerFirst, true)],
            "each copy on its own, the clock file's apart, an unknown name left out"
        );
        assert_ne!(Origin::BeforeRomm.label(), Origin::FromRomm.label());
    }

    #[test]
    fn an_export_is_a_checked_generation_outside_the_game_and_save_folders() {
        let c = Card::new("export");
        let before = c.user_files();
        let g = export(&c.d, &c.resolver(), "gba", &c.rom, "export").unwrap();
        assert!(g.dir.starts_with(c.d.join("Save Exports/gba/Golden Sun")), "{}", g.dir.display());
        assert_eq!(c.user_files(), before, "an export changes nothing of the player's files");
        let back = read_generation(&g.dir);
        assert_eq!(back.verified, Ok(()));
        let m = back.manifest.unwrap();
        assert_eq!((m.system.as_str(), m.rom.as_str(), m.core_library.as_str(), m.core_file.as_str()), ("gba", "Roms/GBA/Golden Sun.gba", "gpSP", "gpsp"));
        assert_eq!(m.rom_size, 14);
        assert_eq!(m.rom_crc32, Some(crc32fast::hash(b"GOLDEN SUN ROM")));
        assert!(!m.rtc_missing);
        assert_eq!(m.files.iter().map(|f| (f.role.as_str(), f.size)).collect::<Vec<_>>(), [("srm", 8), ("rtc", 9)]);
        assert_eq!(m.files[0].sha256, hex(&sha2::Sha256::digest(b"SAVE-ONE")));
        // No clock file: said so, and the copy still checks out.
        std::fs::remove_file(c.save("rtc")).unwrap();
        let g2 = export(&c.d, &c.resolver(), "gba", &c.rom, "export").unwrap();
        assert!(g2.manifest.as_ref().unwrap().rtc_missing);
        assert_eq!(list(&c.d, "gba", &c.rom).len(), 2);
        // A changed byte in a copy: listed, never restorable.
        std::fs::write(g.dir.join("Golden Sun.srm"), b"SAVE-TWO").unwrap();
        let l = list(&c.d, "gba", &c.rom);
        assert!(l.iter().any(|g| g.verified.is_err()));
        // Nothing to export.
        std::fs::remove_file(c.save("srm")).unwrap();
        assert!(export(&c.d, &c.resolver(), "gba", &c.rom, "export").is_err());
    }

    #[test]
    fn a_restore_puts_the_pair_back_keeps_a_safety_copy_and_leaves_slots_alone() {
        let c = Card::new("restore");
        let g = export(&c.d, &c.resolver(), "gba", &c.rom, "export").unwrap();
        std::fs::write(c.save("srm"), b"SAVE-NEWER").unwrap();
        std::fs::write(c.save("rtc"), b"CLOCK-NEWER").unwrap();
        let slot = c.d.join("Saves/CurrentProfile/states/gpSP/Golden Sun.state1");
        let auto = c.d.join("Saves/CurrentProfile/states/gpSP/Golden Sun.state.auto");
        let safety = restore(&c.d, &c.data, &c.resolver(), "gba", &c.rom, &g.dir, quiet()).unwrap().unwrap();
        assert_eq!((c.read("srm").unwrap(), c.read("rtc").unwrap()), (b"SAVE-ONE".to_vec(), b"CLOCK-ONE".to_vec()));
        assert_eq!((std::fs::read(&slot).unwrap(), std::fs::read(&auto).unwrap()), (b"SLOT".to_vec(), b"RA-AUTO".to_vec()));
        let s = read_generation(&safety);
        assert_eq!(s.verified, Ok(()));
        assert_eq!(s.manifest.unwrap().reason, "before restore");
        assert_eq!(std::fs::read(safety.join("Golden Sun.srm")).unwrap(), b"SAVE-NEWER");
        assert!(!pending(&c.data));
        // The way back: the safety copy restores the newer pair.
        restore(&c.d, &c.data, &c.resolver(), "gba", &c.rom, &safety, quiet()).unwrap();
        assert_eq!((c.read("srm").unwrap(), c.read("rtc").unwrap()), (b"SAVE-NEWER".to_vec(), b"CLOCK-NEWER".to_vec()));
        // A copy without a clock file: the newer clock file goes (it is in the safety copy), never a mixed pair.
        std::fs::remove_file(c.save("rtc")).unwrap();
        let no_clock = export(&c.d, &c.resolver(), "gba", &c.rom, "export").unwrap();
        std::fs::write(c.save("rtc"), b"CLOCK-THIRD").unwrap();
        restore(&c.d, &c.data, &c.resolver(), "gba", &c.rom, &no_clock.dir, quiet()).unwrap();
        assert_eq!((c.read("srm").unwrap(), c.read("rtc")), (b"SAVE-NEWER".to_vec(), None));
    }

    /// A stop between the save and the clock file: the next start finishes it before anything else, so the pair is new
    /// and new; with the generation gone it goes back to the safety copy, old and old. Never one of each.
    #[test]
    fn a_stop_between_the_two_files_is_finished_or_rolled_back_never_mixed() {
        let c = Card::new("journal");
        let g = export(&c.d, &c.resolver(), "gba", &c.rom, "export").unwrap();
        std::fs::write(c.save("srm"), b"SAVE-NEWER").unwrap();
        std::fs::write(c.save("rtc"), b"CLOCK-NEWER").unwrap();
        STOP.with(|s| s.set(Some("rename-rtc")));
        assert!(restore(&c.d, &c.data, &c.resolver(), "gba", &c.rom, &g.dir, quiet()).is_err());
        assert!(pending(&c.data), "the journal stays");
        assert_eq!((c.read("srm").unwrap(), c.read("rtc").unwrap()), (b"SAVE-ONE".to_vec(), b"CLOCK-NEWER".to_vec()), "the stop left a mixed pair");
        assert_eq!(recover(&c.d, &c.data), Ok(Some("finished")));
        assert_eq!((c.read("srm").unwrap(), c.read("rtc").unwrap()), (b"SAVE-ONE".to_vec(), b"CLOCK-ONE".to_vec()));
        assert!(!pending(&c.data));

        // Again, and the generation is damaged before the next start: the safety copy goes back.
        std::fs::write(c.save("srm"), b"SAVE-NEWER").unwrap();
        std::fs::write(c.save("rtc"), b"CLOCK-NEWER").unwrap();
        STOP.with(|s| s.set(Some("rename-rtc")));
        assert!(restore(&c.d, &c.data, &c.resolver(), "gba", &c.rom, &g.dir, quiet()).is_err());
        std::fs::write(image(&c.data, "new", 1), b"BROKEN").unwrap();
        assert_eq!(recover(&c.d, &c.data), Ok(Some("rolled back")));
        assert_eq!((c.read("srm").unwrap(), c.read("rtc").unwrap()), (b"SAVE-NEWER".to_vec(), b"CLOCK-NEWER".to_vec()));

        // Neither copy reads: the journal stays (games wait), the files stay as they are.
        std::fs::write(c.save("srm"), b"SAVE-X").unwrap();
        let g3 = export(&c.d, &c.resolver(), "gba", &c.rom, "export").unwrap();
        std::fs::write(c.save("srm"), b"SAVE-Y").unwrap();
        std::fs::write(c.save("rtc"), b"CLOCK-X").unwrap();
        STOP.with(|s| s.set(Some("rename-rtc")));
        assert!(restore(&c.d, &c.data, &c.resolver(), "gba", &c.rom, &g3.dir, quiet()).is_err());
        for side in ["old", "new"] { std::fs::remove_file(image(&c.data, side, 0)).unwrap(); }
        assert!(recover(&c.d, &c.data).is_err());
        assert!(pending(&c.data));
    }

    #[test]
    fn a_restore_refuses_another_game_another_core_a_changed_rom_romm_a_running_game_and_a_shared_save_path() {
        let c = Card::new("refuse");
        let g = export(&c.d, &c.resolver(), "gba", &c.rom, "export").unwrap();
        let before = c.user_files();
        assert!(restore(&c.d, &c.data, &c.resolver(), "gba", &c.rom, &g.dir, Busy { romm: true }).unwrap_err().contains("RomM"));
        {
            std::fs::create_dir_all(&c.data).unwrap();
            let _held = saves::lock_exclusive(&c.data.join("player.lock")).unwrap();
            assert!(restore(&c.d, &c.data, &c.resolver(), "gba", &c.rom, &g.dir, quiet()).unwrap_err().contains("running"));
        }
        // Another game's copy, put in this game's folder by hand.
        let other = c.d.join("Roms/GBA/Other.gba");
        std::fs::write(&other, b"OTHER").unwrap();
        assert!(restore(&c.d, &c.data, &c.resolver(), "gba", &other, &g.dir, quiet()).is_err());
        // The game file changed.
        std::fs::write(&c.rom, b"GOLDEN SUN ROM v2").unwrap();
        assert!(restore(&c.d, &c.data, &c.resolver(), "gba", &c.rom, &g.dir, quiet()).unwrap_err().contains("changed"));
        std::fs::write(&c.rom, b"GOLDEN SUN ROM").unwrap();
        // A same-named game in another system's folder sharing the save path: unclear, refused.
        let twin = c.d.join("Roms/GBC/Golden Sun.gbc");
        std::fs::create_dir_all(twin.parent().unwrap()).unwrap();
        std::fs::write(&twin, b"TWIN").unwrap();
        assert!(restore(&c.d, &c.data, &c.resolver(), "gba", &c.rom, &g.dir, quiet()).is_err(), "two games, one unclear save path");
        let _ = std::fs::remove_file(&other);
        let after: Vec<_> = c.user_files().into_iter().filter(|(p, _)| *p != twin).collect();
        assert_eq!(after, before, "nothing written by a refused restore");
        std::fs::remove_file(&twin).unwrap();
        assert!(restore(&c.d, &c.data, &c.resolver(), "gba", &c.rom, &g.dir, quiet()).is_ok());
    }

    #[test]
    fn the_stamp_is_a_plain_date_and_time() {
        assert_eq!(stamp(0), "1970-01-01 000000");
        assert_eq!(stamp(1_797_028_215), "2026-12-11 223015");
    }
    fn changed_during_restore(kind: &str) {
        let c = Card::new(kind);
        let r = c.resolver();
        let paths = r.selected("gba", &c.rom).unwrap();
        let core = r.library("gba", &c.rom).unwrap().0;
        let g = export(&c.d, &r, "gba", &c.rom, "export").unwrap();
        std::fs::write(paths.srm(), b"keep").unwrap();
        std::fs::write(paths.rtc(), b"time").unwrap();
        let other_rom = c.rom.with_file_name("Other.gba");
        std::fs::write(&other_rom, b"other").unwrap();
        let other = c.resolver().selected("gba", &other_rom).unwrap();
        std::fs::create_dir_all(&other.saves).unwrap();
        std::fs::write(other.srm(), b"unrelated").unwrap();
        STOP.with(|s| s.set(Some("rename-rtc")));
        assert!(restore(&c.d, &c.data, &r, "gba", &c.rom, &g.dir, quiet()).is_err());
        assert_eq!(std::fs::read(paths.srm()).unwrap(), b"SAVE-ONE");
        match kind {
            "rom" => std::fs::write(&c.rom, b"GOLDEN SUN MOD").unwrap(),
            "core" => std::fs::write(core, b"edit").unwrap(),
            _ => std::fs::File::create(&c.rom).unwrap().set_len(FULL_CRC_MAX + 1).unwrap(),
        }
        crate::romm::Romm::default().prepare_launch(&c.d, &c.data).unwrap();
        assert!(!pending(&c.data));
        assert_eq!(std::fs::read(paths.srm()).unwrap(), b"keep");
        assert_eq!(std::fs::read(paths.rtc()).unwrap(), b"time");
        assert_eq!(std::fs::read(other.srm()).unwrap(), b"unrelated");
        assert_eq!(std::fs::read(g.dir.join("Golden Sun.srm")).unwrap(), b"SAVE-ONE");
    }

    #[test]
    fn rc4_replaced_rom() { changed_during_restore("rom"); }

    #[test]
    fn rc4_replaced_core() { changed_during_restore("core"); }

    #[test]
    fn rc4_unhashable_rom() { changed_during_restore("oversize"); }

    #[test]
    fn rc3_moved_restore_rolls_back_only_the_original_private_pair() {
        let c = Card::new("restore-move");
        let r = c.resolver();
        let paths = r.selected("gba", &c.rom).unwrap();
        let g = export(&c.d, &r, "gba", &c.rom, "export").unwrap();
        std::fs::write(paths.srm(), b"keep").unwrap();
        std::fs::write(paths.rtc(), b"time").unwrap();
        STOP.with(|s| s.set(Some("rename-rtc")));
        assert!(restore(&c.d, &c.data, &r, "gba", &c.rom, &g.dir, quiet()).is_err());
        assert_eq!(std::fs::read(paths.srm()).unwrap(), b"SAVE-ONE");
        let moved = c.rom.with_file_name("Elsewhere.gba");
        std::fs::rename(&c.rom, &moved).unwrap();
        let other = c.resolver().selected("gba", &moved).unwrap();
        std::fs::create_dir_all(&other.saves).unwrap();
        std::fs::write(other.srm(), b"unrelated").unwrap();
        assert_eq!(recover(&c.d, &c.data), Ok(Some("rolled back")));
        assert_eq!(std::fs::read(paths.srm()).unwrap(), b"keep");
        assert_eq!(std::fs::read(paths.rtc()).unwrap(), b"time");
        assert_eq!(std::fs::read(other.srm()).unwrap(), b"unrelated");
        assert!(!pending(&c.data));
    }

    #[test]
    fn rc3_replay_survives_moved_game_and_profile() {
        for step in ["moved", "profile"] {
            let c = Card::new(step);
            let paths = c.resolver().selected("gba", &c.rom).unwrap();
            STOP.with(|s| s.set(Some("rename-rtc")));
            assert!(commit_pair(&paths, [Some(Input::Bytes(b"new")), Some(Input::Bytes(b"clock"))], None).is_err());
            if step == "moved" {
                std::fs::rename(&c.rom, c.rom.with_file_name("new.gba")).unwrap();
            } else {
                std::fs::write(c.d.join("RetroArch/.retroarch/retroarch.cfg"), "savefile_directory = \"default\"\n").unwrap();
                assert_ne!(c.save("srm"), paths.srm());
            }
            ready(&c.d, &c.data).unwrap();
            assert_eq!(std::fs::read(paths.srm()).unwrap(), b"new");
            assert_eq!(std::fs::read(paths.rtc()).unwrap(), b"clock");
            assert!(!pending(&c.data));
        }
    }

    #[test]
    fn rc3_replay_reuses_stages_or_rolls_back_without_space() {
        for step in ["rename-rtc", "stage-rtc"] {
            let c = Card::new(&format!("full-{step}"));
            let paths = c.resolver().selected("gba", &c.rom).unwrap();
            STOP.with(|s| s.set(Some(step)));
            assert!(commit_pair(&paths, [Some(Input::Bytes(b"new")), Some(Input::Bytes(b"clock"))], None).is_err());
            STOP.with(|s| s.set(Some("stage-rtc")));
            recover(&c.d, &c.data).unwrap();
            STOP.with(|s| s.set(None));
            assert!(!pending(&c.data));
            let expected = if step == "rename-rtc" { ("new", "clock") } else { ("SAVE-ONE", "CLOCK-ONE") };
            assert_eq!(std::fs::read_to_string(paths.srm()).unwrap(), expected.0);
            assert_eq!(std::fs::read_to_string(paths.rtc()).unwrap(), expected.1);
        }
    }

    #[test]
    fn rc2_crash_boundaries_never_publish_a_mixture() {
        for step in ["parent-sync", "export-rename", "export-sync", "journal", "stage-srm", "stage-rtc",
            "rename-srm", "rename-rtc", "delete-srm", "delete-rtc", "target-sync", "unlink", "journal-sync"] {
            let c = Card::new(step);
            let r = c.resolver();
            for role in ["srm", "rtc"] {
                if step == format!("delete-{role}") { std::fs::remove_file(c.save(role)).unwrap(); }
            }
            let g = export(&c.d, &r, "gba", &c.rom, "export").unwrap();
            let desired = [c.read("srm"), c.read("rtc")];
            for role in ["srm", "rtc"] { std::fs::write(c.save(role), b"previous").unwrap(); }
            STOP.with(|s| s.set(Some(step)));
            assert!(restore(&c.d, &c.data, &r, "gba", &c.rom, &g.dir, quiet()).is_err(), "{step}");
            let committed = !matches!(step, "parent-sync" | "export-rename" | "export-sync" | "journal");
            assert_eq!(pending(&c.data), committed && step != "journal-sync", "{step}");
            if step == "stage-rtc" { assert_eq!(c.read("srm").unwrap(), b"previous"); }
            if pending(&c.data) {
                STOP.with(|s| s.set(Some("target-sync")));
                let count = list(&c.d, "gba", &c.rom).len();
                assert!(export(&c.d, &r, "gba", &c.rom, "export").is_err(), "{step}");
                assert!(pending(&c.data));
                assert_eq!(list(&c.d, "gba", &c.rom).len(), count);
            }
            let done = export(&c.d, &r, "gba", &c.rom, "export").unwrap();
            let bytes = ["srm", "rtc"].map(|role| std::fs::read(done.dir.join(format!("Golden Sun.{role}"))).ok());
            assert_eq!(bytes, if committed { desired } else { [Some(b"previous".to_vec()), Some(b"previous".to_vec())] }, "{step}");
        }
    }

    #[test]
    fn rc2_recovery_rejects_foreign_paths_even_with_a_valid_checksum() {
        use std::os::unix::fs::symlink;
        let c = Card::new("paths");
        let r = c.resolver();
        let g = export(&c.d, &r, "gba", &c.rom, "export").unwrap();
        let marker = c.data.join(JOURNAL);
        let slot = c.d.join("Saves/CurrentProfile/states/gpSP/Golden Sun.state1");
        let foreign = serde_json::json!({"schema":1,"generation":g.dir,"safety":null,"srm":slot,"rtc":c.save("rtc")});
        std::fs::write(&marker, foreign.to_string()).unwrap();
        assert!(recover(&c.d, &c.data).is_err());
        assert_eq!(std::fs::read(&slot).unwrap(), b"SLOT");
        std::fs::remove_file(&marker).unwrap();
        std::fs::write(c.save("rtc"), b"older").unwrap();
        STOP.with(|s| s.set(Some("rename-rtc")));
        assert!(restore(&c.d, &c.data, &r, "gba", &c.rom, &g.dir, quiet()).is_err());
        let original = std::fs::read(&marker).unwrap();
        let (j, _): (Journal, String) = serde_json::from_slice(&original).unwrap();
        for change in ["schema", "parent", "absolute", "binding", "library"] {
            let mut j = j.clone();
            match change {
                "schema" => j.schema += 1,
                "parent" => j.rom = PathBuf::from("Roms/../Roms/GBA/Golden Sun.gba"),
                "absolute" => j.rom = c.rom.clone(),
                "binding" => j.binding.clear(),
                _ => j.library = "other".into(),
            }
            let checksum = hex(&sha2::Sha256::digest(serde_json::to_vec(&j).unwrap()));
            std::fs::write(&marker, serde_json::to_vec(&(j, checksum)).unwrap()).unwrap();
            assert!(recover(&c.d, &c.data).is_err(), "{change}");
            assert_eq!(c.read("rtc").unwrap(), b"older");
        }
        std::fs::write(&marker, original).unwrap();
        std::fs::write(&c.rom, b"CHANGED").unwrap();
        assert_eq!(recover(&c.d, &c.data), Ok(Some("rolled back")));
        assert_eq!(c.read("rtc").unwrap(), b"older");
        std::fs::write(&c.rom, b"GOLDEN SUN ROM").unwrap();
        STOP.with(|s| s.set(Some("rename-rtc")));
        assert!(restore(&c.d, &c.data, &r, "gba", &c.rom, &g.dir, quiet()).is_err());
        assert!(pending(&c.data));
        let held = lock(&c.d, &c.data).unwrap();
        assert!(recover(&c.d, &c.data).is_err());
        assert!(export(&c.d, &r, "gba", &c.rom, "export").is_err());
        drop(held);
        let rtc = c.save("rtc");
        std::fs::remove_file(&rtc).unwrap();
        symlink(&slot, &rtc).unwrap();
        assert!(recover(&c.d, &c.data).is_err());
        assert_eq!(std::fs::read(&slot).unwrap(), b"SLOT");
        assert!(rtc.is_symlink());
        std::fs::remove_file(&rtc).unwrap();
        std::fs::write(&rtc, b"older").unwrap();
        let root = c.data.join("games-v2");
        std::fs::rename(&root, c.d.join("foreign")).unwrap();
        symlink(c.d.join("foreign"), &root).unwrap();
        assert!(recover(&c.d, &c.data).is_err());
        assert_eq!(std::fs::read(&rtc).unwrap(), b"older");
    }

    #[test]
    fn rc2_generation_rejects_aliases_duplicates_changed_builds_and_bad_clock() {
        use std::os::unix::fs::symlink;
        let c = Card::new("strict");
        let r = c.resolver();
        let g = export(&c.d, &r, "gba", &c.rom, "export").unwrap();
        let mut m = g.manifest.unwrap();
        m.files.push(m.files[0].clone());
        assert!(verify(&g.dir, &m).is_err());
        m.files.pop();
        std::fs::copy(g.dir.join("Golden Sun.srm"), g.dir.join("other.srm")).unwrap();
        m.files[0].name = "other.srm".into();
        assert!(verify(&g.dir, &m).is_err());
        let core = r.library("gba", &c.rom).unwrap().0;
        std::fs::write(&core, b"CORE").unwrap();
        assert!(restore(&c.d, &c.data, &r, "gba", &c.rom, &g.dir, quiet()).is_err());
        std::fs::write(core, b"core").unwrap();
        std::fs::remove_file(c.save("rtc")).unwrap();
        std::fs::create_dir(c.save("rtc")).unwrap();
        assert!(export(&c.d, &r, "gba", &c.rom, "export").is_err());
        std::fs::remove_dir(c.save("rtc")).unwrap();
        let root = c.d.join(EXPORT_DIR);
        std::fs::rename(&root, c.d.join("off-card")).unwrap();
        symlink(c.d.join("off-card"), root).unwrap();
        assert!(export(&c.d, &r, "gba", &c.rom, "export").is_err());
        assert!(restore(&c.d, &c.data, &r, "gba", &c.rom, &g.dir, quiet()).is_err());
        assert!(read_generation(&g.dir).verified.is_err());
    }
}
