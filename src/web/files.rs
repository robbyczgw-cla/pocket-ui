//! Uploads from the browser, and what the upload page needs to know: where a file may go, under which name, whether
//! it fits, the BIOS files pocket-core looks for (`hostsys`), and the PortMaster ports that wait for the player's files
//! (`port_files`).
//!
//! The rules, all checked here and unit-tested:
//! - Only three kinds of place: a game system's ROM folder (from es_systems.cfg, inside `/storage/roms`, never
//!   `ports`, `bios`, `PortMaster` or `savestates`, never a system that runs scripts), `roms/bios` (and its `dc/`
//!   folder for the arcade sets hostsys names), and the folder of an installed port that waits for the player's files,
//!   `roms/ports/<port>/…`, where its instructions want them; never a script or a program there.
//! - A ROM must have one of its system's extensions. Names are cut to their last part, control characters and the
//!   characters Windows and the share refuse are replaced, no leading dot, at most 200 bytes. A folder upload's
//!   relative path is cleaned segment by segment; `..`, empty segments and links are refused.
//! - The file is written to a temporary name in `roms/.pocket-ui-uploads` (created exclusively, not through a link), synced,
//!   and renamed into place with `RENAME_NOREPLACE`, so an existing file is replaced only when the player confirmed
//!   it (`overwrite`). Anything that goes wrong removes the temporary file.
//! - At most [`MAX_ROM`], [`MAX_BIOS`] or [`MAX_PORT`] bytes, and never more than the card's free space less
//!   [`RESERVE`].

use std::io::{self, Read};
#[cfg(not(feature = "brick"))]
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// A game file: PS2 and GameCube images are the largest (a dual-layer DVD is 8.5 GB).
pub const MAX_ROM: u64 = 9 << 30;
/// BIOS files are small; the largest sets (NAOMI, PS2) are a few MB.
pub const MAX_BIOS: u64 = 128 << 20;
/// One file of a port's game data.
pub const MAX_PORT: u64 = 9 << 30;
/// A soft-patch file (`.ips`, `.bps` or `.ups`).
pub const MAX_PATCH: u64 = crate::softpatch::MAX_PATCH;
/// Left free on the card after an upload: saves and states must still fit.
pub const RESERVE: u64 = 256 << 20;
/// Bytes of a name (ext4 allows 255; room for the temporary file's suffix).
const NAME_MAX: usize = 200;
/// Folders deep in a port upload.
const DEPTH_MAX: usize = 12;
/// Folders under `/storage/roms` nothing is ever uploaded into.
pub const NEVER: &[&str] = &["ports", "bios", "portmaster", "savestates"];

/// The folders uploads go into; tests point them at a temporary folder.
#[derive(Clone, Debug)]
pub struct Roots {
    pub roms: PathBuf,
    pub bios: PathBuf,
    pub ports: PathBuf,
    /// Where HOME + A in a game saves its pictures (`screenshot`); read-only for the companion.
    pub screenshots: PathBuf,
    /// Save states (`slots::states_dir`, `<states>/<system>/`): a game's states are read, and put back from the browser
    /// with a backup of the one replaced (`saves.rs`).
    pub states: PathBuf,
    /// Where the games' saves are when not beside the games: the Brick's and dArkOS's `POCKET_CORE_SAVE_DIR`, with the
    /// games' layout below it (`<saves>/<system>/<game>.srm`, as `app_pocket_sync::card_layout`). None: beside the games.
    pub saves: Option<PathBuf>,
    /// Uploads under way, as temporary files ([`UPLOADS_DIR`] in the ROMs folder: the same file system, so the rename
    /// into place is atomic). Only pocket-ui writes there, so only there are leftovers swept.
    pub uploads: PathBuf,
}

/// The saves' own folder on the Brick and dArkOS; None on ROCKNIX (beside the games).
fn own_saves_dir() -> Option<PathBuf> {
    #[cfg(feature = "brick")]
    if let Some(s) = std::env::var_os("POCKET_CORE_SAVE_DIR").filter(|s| !s.is_empty()) {
        return Some(PathBuf::from(s));
    }
    None
}

/// The folder of uploads under way, hidden in the ROMs folder (no system reads a folder starting with ".").
pub const UPLOADS_DIR: &str = ".pocket-ui-uploads";

impl Default for Roots {
    /// Android: the ROMs folder of internal storage the handheld view reads (`android_handheld::roms_roots`), its `bios` folder
    /// (where the view and the player look for BIOS files) and the app's screenshots (`POCKETUI_SCREENSHOTS`). Saves stay the
    /// player's own (`api::android_saves`).
    #[cfg(target_os = "android")]
    fn default() -> Self {
        let roms = crate::android_handheld::roms_roots(Path::new("/storage")).into_iter().next().unwrap_or_else(|| PathBuf::from("/storage/emulated/0/ROMs"));
        Roots {
            bios: roms.join("bios"),
            ports: roms.join("ports"),
            screenshots: crate::screenshot::dir(),
            states: crate::slots::states_dir(),
            saves: None,
            uploads: roms.join(UPLOADS_DIR),
            roms,
        }
    }

    #[cfg(not(target_os = "android"))]
    fn default() -> Self {
        Roots {
            roms: PathBuf::from("/storage/roms"),
            bios: crate::hostsys::bios_dir(),
            ports: PathBuf::from(crate::ports::PORTS_DIR),
            screenshots: crate::screenshot::dir(),
            states: crate::slots::states_dir(),
            saves: own_saves_dir(),
            uploads: PathBuf::from("/storage/roms").join(UPLOADS_DIR),
        }
    }
}

impl Roots {
    /// The same layout under `roms` (tests, the virtual device).
    pub fn under(roms: &Path) -> Roots {
        Roots { roms: roms.to_path_buf(), bios: roms.join("bios"), ports: roms.join("ports"), screenshots: roms.join("screenshots"), states: roms.join("savestates"), saves: None, uploads: roms.join(UPLOADS_DIR) }
    }
}

/// Why an upload was refused or failed; each is one status code and a sentence for the page.
#[derive(Debug, PartialEq)]
pub enum Refused {
    /// The name, the place or the file type is not allowed.
    NotAllowed(String),
    /// The file content failed validation before being placed (e.g. a damaged patch file).
    Invalid(String),
    /// A file of that name is there and the player did not say to replace it.
    Exists(String),
    TooBig(String),
    NoSpace(String),
    /// The browser sent less than it announced.
    Short,
    /// A piece of an upload in pieces ([`Partial`]) that does not start where the upload stands: the bytes the Pocket
    /// has, so the browser can go on from there.
    Offset(u64),
    Io(String),
}

impl Refused {
    pub fn status(&self) -> u16 {
        match self {
            Refused::NotAllowed(_) => 403,
            Refused::Invalid(_) => 400,
            Refused::Exists(_) => 409,
            Refused::TooBig(_) => 413,
            Refused::NoSpace(_) => 507,
            Refused::Short => 400,
            Refused::Offset(_) => 416,
            Refused::Io(_) => 500,
        }
    }

    pub fn message(&self) -> String {
        match self {
            Refused::NotAllowed(m) | Refused::Invalid(m) | Refused::Exists(m) | Refused::TooBig(m) | Refused::NoSpace(m) | Refused::Io(m) => m.clone(),
            Refused::Short => "The upload was cut off. Nothing was kept.".into(),
            Refused::Offset(at) => format!("That piece does not follow the {at} bytes the Pocket has."),
        }
    }
}

/// Characters that change how a name looks without being seen: zero-width ones, the marks and overrides of the
/// writing direction ("evil\u{202e}abg.sh" shows as "evilhs.gba"), the byte-order mark, and the Unicode slashes that
/// look like path separators.
fn invisible_or_lookalike(c: char) -> bool {
    matches!(c, '\u{00ad}' | '\u{061c}' | '\u{180e}' | '\u{200b}'..='\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}' | '\u{fff9}'..='\u{fffb}')
        || matches!(c, '\u{2215}' | '\u{2044}' | '\u{29f8}' | '\u{ff0f}' | '\u{ff3c}')
}

/// A file name as it may be written: the last part of what the browser sent, with control characters, invisible
/// and look-alike characters ([`invisible_or_lookalike`]) and `\ / : * ? " < > |` turned into `_`, no leading dots or
/// spaces, no trailing dots or spaces, at most 200 bytes (cut at a character boundary, the extension kept). None when
/// nothing usable is left.
pub fn sanitize_name(raw: &str) -> Option<String> {
    let last = raw.rsplit(['/', '\\']).next().unwrap_or("");
    let mut name: String = last.chars().map(|c| if c.is_control() || invisible_or_lookalike(c) || "\\/:*?\"<>|".contains(c) { '_' } else { c }).collect();
    name = name.trim_start_matches(['.', ' ']).trim_end_matches(['.', ' ']).to_string();
    if name.is_empty() || name == "." || name == ".." {
        return None;
    }
    if name.len() > NAME_MAX {
        let (stem, ext) = match name.rfind('.') {
            Some(i) if name.len() - i <= 16 => (name[..i].to_string(), name[i..].to_string()),
            _ => (name.clone(), String::new()),
        };
        let mut cut = NAME_MAX - ext.len();
        while !stem.is_char_boundary(cut) {
            cut -= 1;
        }
        name = format!("{}{ext}", stem[..cut].trim_end());
    }
    Some(name)
}

/// A relative path from a folder upload ("Game/data/pak0.pak"), each segment cleaned like a name. None for `..`, an
/// empty segment in the middle, an absolute path or more than twelve levels.
pub fn sanitize_rel(raw: &str) -> Option<Vec<String>> {
    if raw.starts_with('/') || raw.starts_with('\\') {
        return None;
    }
    let parts: Vec<&str> = raw.split(['/', '\\']).collect();
    if parts.is_empty() || parts.len() > DEPTH_MAX {
        return None;
    }
    let mut out = Vec::new();
    for p in parts {
        if p == ".." || p == "." || p.is_empty() {
            return None;
        }
        out.push(sanitize_name(p)?);
    }
    Some(out)
}

/// The extension of `name` that `exts` lists, longest first ("game.p8.png" is a `p8.png`); None when it has none of
/// them.
pub fn matching_ext<'a>(name: &str, exts: &'a [String]) -> Option<&'a str> {
    let lower = name.to_lowercase();
    exts.iter().filter(|e| !e.is_empty() && lower.ends_with(&format!(".{e}")) && lower.len() > e.len() + 1).max_by_key(|e| e.len()).map(String::as_str)
}

/// Systems that hold programs rather than games (ROCKNIX's ports and tools are scripts the Pocket runs as root).
fn runs_programs(sys: &crate::library::SysInfo) -> bool {
    sys.id == "ports" || sys.extensions.iter().any(|e| matches!(e.as_str(), "sh" | "bash" | "py" | "elf" | "run" | "bin.sh"))
}

/// The folder an upload for `sys` goes into, if uploads may go there at all: inside the ROMs root, not one of the
/// [`NEVER`] folders, not through a link that leads elsewhere.
pub fn system_folder(roots: &Roots, sys: &crate::library::SysInfo) -> Result<PathBuf, Refused> {
    let no = |why: &str| Err(Refused::NotAllowed(format!("{}: {why}", sys.name)));
    if runs_programs(sys) {
        return no("this folder holds programs, not games. Use PortMaster on the Pocket.");
    }
    let dir = sys.path.clone();
    let Ok(rel) = dir.strip_prefix(&roots.roms) else {
        return no("its games are not in the ROMs folder.");
    };
    let first = rel.components().next().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).unwrap_or_default();
    if rel.as_os_str().is_empty() || NEVER.contains(&first.as_str()) || rel.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
        return no("uploads can't go there.");
    }
    inside(&roots.roms, &dir, None).map_err(|m| Refused::NotAllowed(format!("{}: {m}", sys.name)))
}

/// Whether uploads for `sys` are offered at all (without making its folder).
pub fn system_folder_ok(roots: &Roots, sys: &crate::library::SysInfo) -> bool {
    if runs_programs(sys) {
        return false;
    }
    let Ok(rel) = sys.path.strip_prefix(&roots.roms) else { return false };
    let first = rel.components().next().map(|c| c.as_os_str().to_string_lossy().to_lowercase()).unwrap_or_default();
    !rel.as_os_str().is_empty() && !NEVER.contains(&first.as_str()) && rel.components().all(|c| matches!(c, std::path::Component::Normal(_)))
}

/// `dir` exists (or is made, one level below `root`) and is really inside `root` once links are followed; returns
/// it with every link resolved, and that is the path the upload is written through. The first folder below `root`,
/// after resolving, must not be one of the [`NEVER`] folders (a link `roms/gba` → `roms/ports` is refused),
/// except `allowed` (the BIOS folder for BIOS files, `ports` for a port's own folder).
fn inside(root: &Path, dir: &Path, allowed: Option<&str>) -> Result<PathBuf, String> {
    if !dir.exists() {
        if dir.parent() != Some(root) {
            return Err("that folder is missing.".into());
        }
        // Two uploads at once may both find it missing: the second one's "exists" is fine.
        match std::fs::create_dir(dir) {
            Err(e) if e.kind() != std::io::ErrorKind::AlreadyExists => return Err(format!("can't make the folder: {e}")),
            _ => {}
        }
    }
    let real_root = root.canonicalize().map_err(|_| "the ROMs folder is missing.".to_string())?;
    let real = dir.canonicalize().map_err(|_| "that folder is missing.".to_string())?;
    let Ok(rel) = real.strip_prefix(&real_root) else {
        return Err("that folder leads outside the ROMs folder.".into());
    };
    let first = rel.components().next().map(|c| c.as_os_str().to_string_lossy().to_lowercase());
    match first {
        None => Err("that folder leads outside the ROMs folder.".into()),
        Some(f) if NEVER.contains(&f.as_str()) && allowed != Some(f.as_str()) => Err("that folder leads where uploads can't go.".into()),
        Some(_) => Ok(real),
    }
}

/// Where a ROM called `raw` for `sys` is written.
pub fn rom_target(roots: &Roots, sys: &crate::library::SysInfo, raw: &str) -> Result<PathBuf, Refused> {
    let name = sanitize_name(raw).ok_or_else(|| Refused::NotAllowed("That file name can't be used.".into()))?;
    let dir = system_folder(roots, sys)?;
    if matching_ext(&name, &sys.extensions).is_none() {
        let shown: Vec<String> = sys.extensions.iter().take(8).map(|e| format!(".{e}")).collect();
        return Err(Refused::NotAllowed(format!("{} takes {} files, not this one.", sys.name, shown.join(", "))));
    }
    Ok(dir.join(name))
}

/// Where a soft patch called `raw` for `rom` is written: `<rom dir>/patches/<rom stem>/<sanitized name>`.
/// Validates patch extension, checks `rom` is patchable (no disc images or folders), and guards every created folder
/// against symlink escapes outside `roots.roms`.
pub fn patch_target(roots: &Roots, rom: &Path, raw: &str) -> Result<PathBuf, Refused> {
    let name = sanitize_name(raw).ok_or_else(|| Refused::NotAllowed("That file name can't be used.".into()))?;
    let ext = Path::new(&name).extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).unwrap_or_default();
    if !matches!(ext.as_str(), "ips" | "bps" | "ups") {
        return Err(Refused::NotAllowed("Choose an .ips, .bps or .ups patch file.".into()));
    }
    if !crate::softpatch::is_patchable(rom, &[]) {
        return Err(Refused::NotAllowed("This game can't be soft-patched on the Pocket. Patch disc images on a computer instead.".into()));
    }
    let rom_dir = rom.parent().ok_or_else(|| Refused::NotAllowed("That game's folder is missing.".into()))?;
    let stem = rom.file_stem().and_then(|s| s.to_str()).filter(|s| !s.is_empty() && !s.contains(['/', '\\']) && *s != "." && *s != "..")
        .ok_or_else(|| Refused::NotAllowed("That game's file name can't be used for patches.".into()))?;
    let mut at = inside(&roots.roms, rom_dir, None).map_err(Refused::NotAllowed)?;
    for seg in [crate::softpatch::PATCHES_DIR, stem] {
        at = at.join(seg);
        match std::fs::symlink_metadata(&at) {
            Ok(m) if m.file_type().is_symlink() || !m.is_dir() => return Err(Refused::NotAllowed(format!("{seg} is in the way."))),
            Ok(_) => {}
            Err(_) => {
                std::fs::create_dir(&at).map_err(|e| Refused::Io(format!("Can't make {seg}: {e}")))?;
            }
        }
    }
    Ok(at.join(name))
}

/// A shell, Python or Perl script by its name.
fn script(name: &str) -> bool {
    let lower = name.to_lowercase();
    [".sh", ".bash", ".py", ".pl"].iter().any(|e| lower.ends_with(e))
}

/// Native code by its name: shared libraries (`.so`, `.so.1`, `.so.1.2`), executables and kernel modules. A port's
/// engine could load these as root; no game data needs them. The content is checked too ([`ELF`]).
fn native(name: &str) -> bool {
    let lower = name.to_lowercase();
    let so = lower.ends_with(".so") || lower.split(".so.").nth(1).is_some_and(|v| !v.is_empty() && v.split('.').all(|p| !p.is_empty() && p.bytes().all(|b| b.is_ascii_digit())));
    so || [".elf", ".ko", ".appimage", ".run", ".bin.sh"].iter().any(|e| lower.ends_with(e))
}

/// The first bytes of a Linux program or library.
const ELF: &[u8] = b"\x7fELF";

/// The paths below `roms/bios` that hostsys names inside a folder ("dc/naomi.zip").
fn bios_subpaths() -> Vec<&'static str> {
    crate::hostsys::SYSTEMS.iter().flat_map(|s| s.bios.iter()).flat_map(|b| b.files.iter().copied()).filter(|f| f.contains('/')).collect()
}

/// Where a BIOS file called `raw` is written: `roms/bios/<name>`, or `roms/bios/dc/<name>` for a file hostsys looks
/// for there (`sub` = "dc").
pub fn bios_target(roots: &Roots, raw: &str, sub: Option<&str>) -> Result<PathBuf, Refused> {
    let name = sanitize_name(raw).ok_or_else(|| Refused::NotAllowed("That file name can't be used.".into()))?;
    if script(&name) || native(&name) {
        return Err(Refused::NotAllowed("Scripts and programs don't go into the BIOS folder.".into()));
    }
    // `roms/bios` itself, made when missing, must not lead outside the ROMs folder.
    let bios = inside(&roots.roms, &roots.bios, Some("bios")).map_err(|m| Refused::NotAllowed(format!("The BIOS folder: {m}")))?;
    match sub.filter(|s| !s.is_empty()) {
        None => Ok(bios.join(name)),
        Some(sub) => {
            let wanted = format!("{sub}/{name}");
            // The folder as hostsys spells it, never as the browser sent it.
            let Some(known) = bios_subpaths().into_iter().find(|p| p.eq_ignore_ascii_case(&wanted)) else {
                return Err(Refused::NotAllowed(format!("{wanted} is not a file pocket-core looks for.")));
            };
            let (sub, _) = known.rsplit_once('/').unwrap_or((known, ""));
            let dir = bios.join(sub);
            if std::fs::symlink_metadata(&dir).is_ok_and(|m| m.file_type().is_symlink()) {
                return Err(Refused::NotAllowed("That folder is a link.".into()));
            }
            std::fs::create_dir_all(&dir).map_err(|e| Refused::Io(format!("Can't make the folder: {e}")))?;
            Ok(dir.join(name))
        }
    }
}

/// Where a port's file goes: the folder its instructions name, `roms/ports/<dir>/<folder>/<rel…>`, else the port's
/// own folder, for a port that is installed and waits for files. Folders on the way are made; none may be a link.
pub fn port_target(roots: &Roots, dir: &str, rel: &str) -> Result<PathBuf, Refused> {
    let ports = ports_needing_files(roots);
    let Some(port) = ports.iter().find(|p| p.dir == dir) else {
        return Err(Refused::NotAllowed("That port is not installed or doesn't need files.".into()));
    };
    let parts = sanitize_rel(rel).ok_or_else(|| Refused::NotAllowed("That path can't be used.".into()))?;
    // A port's launcher runs as root: nothing that a shell, Python or the system would run goes into its folder.
    if parts.last().is_some_and(|n| script(n) || native(n)) {
        return Err(Refused::NotAllowed("Scripts and programs don't go into a port's folder.".into()));
    }
    let mut at = inside(&roots.roms, &roots.ports.join(dir), Some("ports")).map_err(Refused::NotAllowed)?;
    let folder = port.place.split('/').skip(3).map(str::to_string);
    for seg in folder.chain(parts[..parts.len() - 1].iter().cloned()) {
        at = at.join(&seg);
        match std::fs::symlink_metadata(&at) {
            Ok(m) if m.file_type().is_symlink() || !m.is_dir() => return Err(Refused::NotAllowed(format!("{seg} is in the way."))),
            Ok(_) => {}
            Err(_) => {
                std::fs::create_dir(&at).map_err(|e| Refused::Io(format!("Can't make {seg}: {e}")))?;
            }
        }
    }
    Ok(at.join(&parts[parts.len() - 1]))
}

/// Bytes free for us on the file system of `dir`.
pub fn free_space(dir: &Path) -> Option<u64> {
    use std::os::unix::ffi::OsStrExt;
    let c = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
    // SAFETY: statvfs fills the zeroed struct for a valid C string path.
    unsafe {
        let mut st: libc::statvfs = std::mem::zeroed();
        (libc::statvfs(c.as_ptr(), &mut st) == 0).then(|| st.f_bavail as u64 * st.f_frsize as u64)
    }
}

/// Bytes promised to the uploads under way: each counts against the free space until it ends.
static RESERVED: std::sync::Mutex<u64> = std::sync::Mutex::new(0);

/// Whether `len` more bytes fit, with `free` bytes free and `reserved` promised to other uploads: [`RESERVE`] stays
/// free. A card whose free space can't be read takes nothing.
pub fn room(free: Option<u64>, reserved: u64, len: u64, max: u64) -> Result<(), Refused> {
    if len > max {
        return Err(Refused::TooBig(format!("That file is larger than {}.", crate::ports::size_label(max))));
    }
    let Some(free) = free else {
        return Err(Refused::NoSpace("The Pocket can't tell how much space is left on the SD card.".into()));
    };
    let left = free.saturating_sub(reserved);
    if len.saturating_add(RESERVE) > left {
        return Err(Refused::NoSpace(format!("Not enough space on the SD card: {} free.", crate::ports::size_label(left.saturating_sub(RESERVE)))));
    }
    Ok(())
}

/// Whether `len` bytes may be written beside `target` now (the upload check).
pub fn fits(target: &Path, len: u64, max: u64) -> Result<(), Refused> {
    let r = RESERVED.lock().unwrap_or_else(|e| e.into_inner());
    let free = free_space(target.parent().unwrap_or(Path::new("/")));
    room(free, *r, len, max)
}

/// Room for one upload, held until it is dropped.
#[derive(Debug)]
pub struct Reservation(u64);

impl Drop for Reservation {
    fn drop(&mut self) {
        let mut r = RESERVED.lock().unwrap_or_else(|e| e.into_inner());
        *r = r.saturating_sub(self.0);
    }
}

/// Measures free space via `measure_free` and reserves room for `len` bytes under the same [`RESERVED`] lock.
/// Keeping the measurement and reservation booking in one critical section guarantees a concurrent upload
/// finishing between `fstatvfs` and booking cannot drop out of `*RESERVED` while its bytes were not yet
/// reflected in the earlier free-space reading.
pub fn reserve_measured<F>(measure_free: F, len: u64, max: u64) -> Result<Reservation, Refused>
where
    F: FnOnce() -> Option<u64>,
{
    let mut r = RESERVED.lock().unwrap_or_else(|e| e.into_inner());
    let free = measure_free();
    room(free, *r, len, max)?;
    *r = r.saturating_add(len);
    Ok(Reservation(len))
}

/// Checks and reserves room for `len` bytes given an already-queried `free` byte count (or `None` when unknown).
/// Fails closed if `free` is `None` and counts against all concurrent uploads holding a [`Reservation`].
pub fn reserve_with_free(free: Option<u64>, len: u64, max: u64) -> Result<Reservation, Refused> {
    reserve_measured(|| free, len, max)
}

/// Checks and reserves room for `len` bytes on the filesystem of an open `DirFd`.
/// Measures `fstatvfs` and books the reservation under the same [`RESERVED`] lock.
pub fn reserve_dir(dir: &crate::fsutil::dirfd::DirFd, len: u64, max: u64) -> Result<Reservation, Refused> {
    reserve_measured(|| dir.fs_space().ok().map(|s| s.free_bytes), len, max)
}

/// Checks and reserves room for `len` bytes beside `target` in one locked step, so uploads at the same time
/// can't all take the same free space or race a finishing upload's drop.
pub fn reserve(target: &Path, len: u64, max: u64) -> Result<Reservation, Refused> {
    let dir = target.parent().unwrap_or(Path::new("/"));
    reserve_measured(|| free_space(dir), len, max)
}

/// Bytes reserved by uploads under way.
pub fn reserved() -> u64 {
    *RESERVED.lock().unwrap_or_else(|e| e.into_inner())
}

/// What a finished upload did.
#[derive(Debug, PartialEq)]
pub struct Written {
    pub bytes: u64,
    pub replaced: bool,
}

/// What an upload asks between its chunks.
pub struct Gate<'a> {
    /// A game runs: wait.
    pub wait: &'a dyn Fn() -> bool,
    /// The companion was switched off: stop, keep nothing.
    pub abort: &'a dyn Fn() -> bool,
    /// Refuse a file that starts like a program (port files).
    pub no_programs: bool,
}

fn never() -> bool {
    false
}

impl Gate<'_> {
    /// Never waits, never stops (tests).
    pub const OPEN: Gate<'static> = Gate { wait: &never, abort: &never, no_programs: false };
}

/// The temporary file for `target` in the uploads folder `tmp_dir`: hidden, with an ending no system lists.
fn temp_path(tmp_dir: &Path, target: &Path, n: u64) -> PathBuf {
    let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    tmp_dir.join(format!(".{name}.{}-{n}.upload", std::process::id()))
}

/// The uploads folder, made when missing; never a link, never anything but a folder.
fn uploads_dir(tmp_dir: &Path) -> Result<(), Refused> {
    match std::fs::symlink_metadata(tmp_dir) {
        Ok(m) if m.is_dir() && !m.file_type().is_symlink() => Ok(()),
        Ok(_) => Err(Refused::NotAllowed(format!("{} is in the way.", tmp_dir.display()))),
        Err(_) => match std::fs::create_dir(tmp_dir) {
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => Err(Refused::Io(format!("Can't make the uploads folder: {e}"))),
            _ => Ok(()),
        },
    }
}

static TEMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// Removes the temporary files an earlier pocket-ui left in the uploads folder `tmp_dir` (it ended in the middle of an
/// upload): hidden files ending in `.upload` whose process id is not ours. Only there, only plain files, never through
/// a link: a file of that pattern anywhere else (a game folder) is never touched.
pub fn sweep_leftovers(tmp_dir: &Path) {
    let dir = tmp_dir;
    if !std::fs::symlink_metadata(dir).is_ok_and(|m| m.is_dir()) {
        return;
    }
    let ours = format!(".{}-", std::process::id());
    for e in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if !name.starts_with('.') || !name.ends_with(".upload") {
            continue;
        }
        // ".<name>.<pid>-<n>.upload": the pid sits before the last '-'.
        let stem = &name[..name.len() - ".upload".len()];
        let Some(dash) = stem.rfind('-') else { continue };
        let Some(dot) = stem[..dash].rfind('.') else { continue };
        if stem[dot..=dash] == ours || !stem[dot + 1..dash].bytes().all(|b| b.is_ascii_digit()) {
            continue;
        }
        if e.file_type().is_ok_and(|t| t.is_file()) {
            let _ = std::fs::remove_file(e.path());
        }
    }
}

/// Writes `len` bytes from `r` to `target`: a temporary file in `tmp_dir` (`Roots::uploads`), synced, then renamed into place (over an existing file
/// only with `overwrite`). `target`'s folder must be the one the checks resolved (no link in it): it is resolved again
/// just before the rename, and a folder that became a link meanwhile is refused. `gate` is asked between
/// chunks: while a game runs the upload pauses; switched off, it stops.
pub fn receive(r: &mut impl Read, target: &Path, tmp_dir: &Path, len: u64, overwrite: bool, gate: &Gate) -> Result<Written, Refused> {
    receive_checked(r, target, tmp_dir, len, overwrite, gate, |_| Ok(()))
}

/// Like [`receive`], running `check` on the completed temporary file **before** renaming it over `target`.
/// If `check` refuses the file, the temporary file is removed and any existing file at `target` stays untouched.
pub fn receive_checked(
    r: &mut impl Read,
    target: &Path,
    tmp_dir: &Path,
    len: u64,
    overwrite: bool,
    gate: &Gate,
    check: impl FnOnce(&Path) -> Result<(), Refused>,
) -> Result<Written, Refused> {
    use std::os::unix::fs::OpenOptionsExt;
    #[cfg(feature = "brick")]
    let _idle = crate::update::brick_io::IdleIo::enter().map_err(|e| Refused::Io(e.to_string()))?;
    let exists = std::fs::symlink_metadata(target).is_ok();
    if exists && !overwrite {
        return Err(Refused::Exists(format!("{} is there already.", target.file_name().unwrap_or_default().to_string_lossy())));
    }
    if std::fs::symlink_metadata(target).is_ok_and(|m| !m.is_file()) {
        return Err(Refused::NotAllowed("Something that is not a file has that name.".into()));
    }
    uploads_dir(tmp_dir)?;
    sweep_leftovers(tmp_dir);
    let tmp = temp_path(tmp_dir, target, TEMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o644)
        .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(&tmp)
        .map_err(|e| Refused::Io(format!("Can't write there: {e}")))?;
    let result = copy(r, &mut f, len, gate, &mut Vec::new()).and_then(|n| {
        f.sync_all().map_err(|e| Refused::Io(format!("The SD card refused the write: {e}")))?;
        drop(f);
        unchanged_folder(target)?;
        check(&tmp)?;
        place(&tmp, target, overwrite)?;
        Ok(Written { bytes: n, replaced: exists })
    });
    if result.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    if result.is_ok() {
        sync_dir(target);
    }
    result
}

// --- uploads in pieces -----------------------------------------------------------------------------------------

/// The size of the pieces the pages send: small enough that a phone's browser reads each into memory before it sends
/// it (Chrome on Android streams a large file straight from the file picker and breaks off at once; 25.11.2026, a
/// 1.62 GB PS2 disc), large enough that such a disc takes about 200 requests.
pub const PIECE: u64 = 8 << 20;
/// An upload in pieces that got nothing for this long is dropped with its temporary file: the browser has left.
pub const PIECE_IDLE: Duration = Duration::from_secs(60 * 60);

/// An upload that arrives in pieces, each its own request (`/api/upload/start` + `/api/upload/part`, the phone
/// page's `start` + `part`). The same rules as [`receive`]: the size is fixed by the first request and the room for it
/// held ([`Reservation`]) until it ends; the bytes go to a temporary file in the uploads folder; each piece must start
/// exactly where the file stands; the file is put in place only after the last byte, the same way. Dropped before
/// that (cancelled, refused, left for [`PIECE_IDLE`], the server stopped), the temporary file goes: nothing is kept.
#[derive(Debug)]
pub struct Partial {
    target: PathBuf,
    tmp: PathBuf,
    file: Option<std::fs::File>,
    total: u64,
    received: u64,
    overwrite: bool,
    no_programs: bool,
    /// The file's first bytes, for the program check across pieces.
    head: Vec<u8>,
    placed: bool,
    _room: Reservation,
}

impl Partial {
    /// Starts an upload of `total` bytes to `target` (checked by the caller, as for [`receive`]) with the room the
    /// caller reserved. Refused like [`receive`] when a file of that name is there and `overwrite` is not set.
    pub fn begin(target: &Path, tmp_dir: &Path, total: u64, overwrite: bool, no_programs: bool, room: Reservation) -> Result<Partial, Refused> {
        use std::os::unix::fs::OpenOptionsExt;
        let exists = std::fs::symlink_metadata(target).is_ok();
        if exists && !overwrite {
            return Err(Refused::Exists(format!("{} is there already.", target.file_name().unwrap_or_default().to_string_lossy())));
        }
        if std::fs::symlink_metadata(target).is_ok_and(|m| !m.is_file()) {
            return Err(Refused::NotAllowed("Something that is not a file has that name.".into()));
        }
        uploads_dir(tmp_dir)?;
        sweep_leftovers(tmp_dir);
        let tmp = temp_path(tmp_dir, target, TEMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
        let file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o644)
            .custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC)
            .open(&tmp)
            .map_err(|e| Refused::Io(format!("Can't write there: {e}")))?;
        Ok(Partial { target: target.to_path_buf(), tmp, file: Some(file), total, received: 0, overwrite, no_programs, head: Vec::new(), placed: false, _room: room })
    }

    pub fn target(&self) -> &Path {
        &self.target
    }

    pub fn total(&self) -> u64 {
        self.total
    }

    /// The bytes the Pocket has: where the next piece must start.
    pub fn received(&self) -> u64 {
        self.received
    }

    pub fn complete(&self) -> bool {
        self.received == self.total
    }

    /// Adds the piece of `len` bytes read from `r` that starts at `offset`. A piece that does not start where the
    /// file stands is refused ([`Refused::Offset`], nothing read) and one that goes past the announced size too. A
    /// piece cut off on the way is taken back (the file is cut to where it stood) and may come again
    /// ([`Refused::Short`]); after any other refusal the upload is over: drop it ([`Partial::goes_on`]).
    pub fn append(&mut self, r: &mut impl Read, offset: u64, len: u64, gate: &Gate) -> Result<(), Refused> {
        use std::io::{Seek, SeekFrom};
        if offset != self.received {
            return Err(Refused::Offset(self.received));
        }
        if len > self.total - self.received {
            return Err(Refused::TooBig("That piece goes past the end of the file. Nothing was kept.".into()));
        }
        #[cfg(feature = "brick")]
        let _idle = crate::update::brick_io::IdleIo::enter().map_err(|e| Refused::Io(e.to_string()))?;
        let gate = Gate { wait: gate.wait, abort: gate.abort, no_programs: self.no_programs };
        let Some(f) = self.file.as_mut() else { return Err(Refused::Short) };
        match copy(r, f, len, &gate, &mut self.head) {
            Ok(n) => {
                self.received += n;
                Ok(())
            }
            Err(Refused::Short) => {
                f.set_len(self.received).and_then(|()| f.seek(SeekFrom::Start(self.received)).map(drop)).map_err(|e| Refused::Io(format!("The SD card refused the write: {e}")))?;
                self.head.truncate(self.received.min(ELF.len() as u64) as usize);
                Err(Refused::Short)
            }
            Err(e) => Err(e),
        }
    }

    /// After this refusal from [`Partial::append`] the upload may go on (the browser sends the piece again).
    pub fn goes_on(e: &Refused) -> bool {
        matches!(e, Refused::Short | Refused::Offset(_))
    }

    /// Puts the whole file in place as [`receive`] does: synced, `check`ed (the phone page reads a disc sheet again),
    /// renamed over an existing file only with `overwrite`.
    pub fn finish(&mut self, check: impl FnOnce(&Path) -> Result<(), Refused>) -> Result<Written, Refused> {
        if !self.complete() || self.file.is_none() {
            return Err(Refused::Short);
        }
        if let Some(f) = self.file.take() {
            f.sync_all().map_err(|e| Refused::Io(format!("The SD card refused the write: {e}")))?;
        }
        check(&self.tmp)?;
        unchanged_folder(&self.target)?;
        let exists = std::fs::symlink_metadata(&self.target).is_ok();
        place(&self.tmp, &self.target, self.overwrite)?;
        self.placed = true;
        sync_dir(&self.target);
        Ok(Written { bytes: self.total, replaced: exists })
    }
}

impl Drop for Partial {
    fn drop(&mut self) {
        if !self.placed {
            drop(self.file.take());
            let _ = std::fs::remove_file(&self.tmp);
        }
    }
}

/// The uploads in pieces under way on one server, by the id its first answer gave the browser (random: one browser
/// can't add to another's file by counting).
pub struct Pieces<S> {
    map: std::sync::Mutex<std::collections::HashMap<String, (std::time::Instant, std::sync::Arc<std::sync::Mutex<S>>)>>,
    idle: Duration,
}

impl<S> Default for Pieces<S> {
    fn default() -> Self {
        Pieces::with_idle(PIECE_IDLE)
    }
}

impl<S> Pieces<S> {
    /// Uploads are dropped after `idle` without a piece (tests make it short).
    pub fn with_idle(idle: Duration) -> Self {
        Pieces { map: std::sync::Mutex::new(std::collections::HashMap::new()), idle }
    }

    fn map(&self) -> std::sync::MutexGuard<'_, std::collections::HashMap<String, (std::time::Instant, std::sync::Arc<std::sync::Mutex<S>>)>> {
        self.map.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// Drops the uploads left for longer than `idle` and those `stale` says a new one replaces (the browser started
    /// the same file again): their temporary files go and their room is free. One that a request is adding to right
    /// now stays. Called before a new upload reserves its room. Gives the dropped ones to the caller, outside the
    /// lock (the phone page marks their rows; dropping them removes the temporary files).
    pub fn sweep(&self, stale: impl Fn(&S) -> bool) -> Vec<S> {
        let mut map = self.map();
        let gone: Vec<String> = map
            .iter()
            .filter(|(_, (at, p))| std::sync::Arc::strong_count(p) == 1 && (at.elapsed() >= self.idle || p.try_lock().is_ok_and(|g| stale(&g))))
            .map(|(k, _)| k.clone())
            .collect();
        let dropped: Vec<_> = gone.iter().filter_map(|k| map.remove(k)).collect();
        drop(map);
        dropped.into_iter().filter_map(|(_, p)| std::sync::Arc::try_unwrap(p).ok()).map(|m| m.into_inner().unwrap_or_else(|e| e.into_inner())).collect()
    }

    /// Keeps `s` and gives its id.
    pub fn add(&self, s: S) -> String {
        let id = piece_id();
        self.map().insert(id.clone(), (std::time::Instant::now(), std::sync::Arc::new(std::sync::Mutex::new(s))));
        id
    }

    /// The upload `id`, its clock started again; None when it is unknown or was left too long (and is dropped now).
    pub fn get(&self, id: &str) -> Option<std::sync::Arc<std::sync::Mutex<S>>> {
        let mut map = self.map();
        let (at, p) = map.get_mut(id)?;
        if at.elapsed() >= self.idle && std::sync::Arc::strong_count(p) == 1 {
            let old = map.remove(id);
            drop(map);
            drop(old);
            return None;
        }
        *at = std::time::Instant::now();
        Some(p.clone())
    }

    /// Takes the upload `id` out: done, refused or cancelled. It is dropped when the last request holding it ends.
    pub fn remove(&self, id: &str) -> Option<std::sync::Arc<std::sync::Mutex<S>>> {
        self.map().remove(id).map(|(_, p)| p)
    }

    /// Takes every upload out (the server stops); dropped when no request holds them any more.
    pub fn clear(&self) {
        let all: Vec<_> = self.map().drain().collect();
        drop(all);
    }

    pub fn len(&self) -> usize {
        self.map().len()
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }
}

/// Reads and drops the rest of a refused piece (at most 64 MB): a server that closes with a body still unread resets
/// the connection, and the browser sees "no answer" instead of why (a whole piece sent again after a lost answer would
/// go again and again).
pub fn discard(r: &mut impl Read, len: u64) {
    let _ = io::copy(&mut r.take(len.min(64 << 20)), &mut io::sink());
}

/// 16 hex digits from the kernel's random source (a clock and a counter where it can't be read).
fn piece_id() -> String {
    let mut b = [0u8; 8];
    if std::fs::File::open("/dev/urandom").and_then(|mut f| f.read_exact(&mut b)).is_err() {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos() as u64).unwrap_or(0);
        b = (t ^ TEMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed).rotate_left(32)).to_le_bytes();
    }
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// A picture for a browser (box art, a game's snap or title, a screenshot, an album photo): at most `max` bytes, read
/// only when the file itself is no link (`O_NOFOLLOW`) and the file the kernel opened lies in `root` (the data or
/// screenshots folder, resolved), so a link on the card never lets a browser read anything outside it. None otherwise.
pub fn read_inside(path: &Path, root: &Path, max: u64) -> Option<Vec<u8>> {
    use std::os::unix::fs::OpenOptionsExt;
    let f = std::fs::OpenOptions::new().read(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC | libc::O_NONBLOCK).open(path).ok()?;
    let m = f.metadata().ok()?;
    if !m.is_file() || m.len() > max {
        return None;
    }
    let root = root.canonicalize().ok()?;
    if !opened_path(&f, path)?.starts_with(&root) {
        return None;
    }
    let mut bytes = Vec::new();
    f.take(max).read_to_end(&mut bytes).ok()?;
    Some(bytes)
}

/// Where the open file `f` really is: the kernel's own name for it (`/proc/self/fd`), so no link along the way and no
/// folder swapped meanwhile can hide it.
#[cfg(any(target_os = "linux", target_os = "android"))]
fn opened_path(f: &std::fs::File, _path: &Path) -> Option<PathBuf> {
    use std::os::fd::AsRawFd;
    std::fs::read_link(format!("/proc/self/fd/{}", f.as_raw_fd())).ok()
}

#[cfg(not(any(target_os = "linux", target_os = "android")))]
fn opened_path(_f: &std::fs::File, path: &Path) -> Option<PathBuf> {
    path.canonicalize().ok()
}

/// The target's folder, resolved now, is still the path it was written through: no folder on the way became a link.
fn unchanged_folder(target: &Path) -> Result<(), Refused> {
    let dir = target.parent().unwrap_or(Path::new("/"));
    match dir.canonicalize() {
        Ok(real) if real == dir => Ok(()),
        _ => Err(Refused::NotAllowed("A folder along the path changed during the upload. Nothing was kept.".into())),
    }
}

/// Copies `len` bytes from `r` to `w`. `head` holds the file's first bytes seen so far (an upload in pieces keeps it
/// between them), for the program check.
fn copy(r: &mut impl Read, w: &mut std::fs::File, len: u64, gate: &Gate, head: &mut Vec<u8>) -> Result<u64, Refused> {
    #[cfg(feature = "brick")]
    let mut pacer = crate::update::brick_io::Pacer::new();
    let off = || Refused::Io("The web companion was switched off. Nothing was kept.".into());
    let mut buf = vec![0u8; 256 * 1024];
    let mut done = 0u64;
    // A game that runs for hours: the browser has long given up, so does the upload (after 30 minutes).
    let mut waited = Duration::ZERO;
    while done < len {
        while (gate.wait)() {
            if (gate.abort)() {
                return Err(off());
            }
            if waited >= Duration::from_secs(30 * 60) {
                return Err(Refused::Io("A game was running for too long; the upload stopped. Nothing was kept.".into()));
            }
            std::thread::sleep(Duration::from_millis(500));
            waited += Duration::from_millis(500);
        }
        if (gate.abort)() {
            return Err(off());
        }
        let want = buf.len().min((len - done) as usize);
        let n = match r.read(&mut buf[..want]) {
            Ok(0) => return Err(Refused::Short),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => return Err(Refused::Short),
        };
        if gate.no_programs && head.len() < ELF.len() {
            head.extend_from_slice(&buf[..n.min(ELF.len() - head.len())]);
            if head.len() == ELF.len() && head.as_slice() == ELF {
                return Err(Refused::NotAllowed("That file is a program. Programs don't go into a port's folder. Nothing was kept.".into()));
            }
        }
        #[cfg(feature = "brick")]
        let written = pacer.write(&buf[..n], w);
        #[cfg(not(feature = "brick"))]
        let written = w.write_all(&buf[..n]);
        written.map_err(|e| Refused::Io(format!("The SD card refused the write: {e}")))?;
        done += n as u64;
    }
    if (gate.abort)() {
        return Err(off());
    }
    Ok(done)
}

/// Renames `tmp` to `target`; without `overwrite` it fails rather than replace a file that appeared meanwhile.
fn place(tmp: &Path, target: &Path, overwrite: bool) -> Result<(), Refused> {
    let exists_err = || Refused::Exists(format!("{} is there already.", target.file_name().unwrap_or_default().to_string_lossy()));
    if overwrite {
        return std::fs::rename(tmp, target).map_err(|e| Refused::Io(format!("Can't put the file in place: {e}")));
    }
    match rename_noreplace(tmp, target) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => Err(exists_err()),
        Err(e) => Err(Refused::Io(format!("Can't put the file in place: {e}"))),
    }
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn is_renameat2_unsupported(e: &io::Error) -> bool {
    e.raw_os_error().is_some_and(|code| {
        code == libc::EINVAL || code == libc::ENOSYS || code == libc::EOPNOTSUPP || code == libc::ENOTSUP
    })
}

fn is_hardlink_unsupported(e: &io::Error) -> bool {
    e.raw_os_error().is_some_and(|code| {
        code == libc::EPERM || code == libc::EOPNOTSUPP || code == libc::ENOTSUP || code == libc::ENOSYS
    })
}

#[cfg(any(target_os = "linux", target_os = "android"))]
fn sys_renameat2_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;
    let (a, b) = (std::ffi::CString::new(from.as_os_str().as_bytes())?, std::ffi::CString::new(to.as_os_str().as_bytes())?);
    const RENAME_NOREPLACE: libc::c_uint = 1;
    // SAFETY: renameat2 with two valid C strings relative to the working directory.
    let rc = unsafe { libc::syscall(libc::SYS_renameat2, libc::AT_FDCWD, a.as_ptr(), libc::AT_FDCWD, b.as_ptr(), RENAME_NOREPLACE) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

#[cfg(test)]
#[derive(Clone, Copy)]
struct SimulatedRenameErrors {
    renameat2: Option<i32>,
    hard_link: Option<i32>,
    reserved_calls: usize,
}

#[cfg(test)]
thread_local! {
    static SIMULATED_RENAME: std::cell::Cell<Option<SimulatedRenameErrors>> = const { std::cell::Cell::new(None) };
}

/// Simulates unsupported `renameat2` / `hard_link` errnos for [`rename_noreplace`] on the current thread
/// (such as FAT32/exFAT SD cards returning `EINVAL` + `EPERM`) and counts fallback calls to [`rename_reserving`].
#[cfg(test)]
pub(crate) struct RenameFallbackGuard {
    prev: Option<SimulatedRenameErrors>,
}

#[cfg(test)]
impl RenameFallbackGuard {
    pub(crate) fn new(renameat2: Option<i32>, hard_link: Option<i32>) -> Self {
        let prev = SIMULATED_RENAME.with(|c| {
            c.replace(Some(SimulatedRenameErrors { renameat2, hard_link, reserved_calls: 0 }))
        });
        Self { prev }
    }

    pub(crate) fn reserved_calls(&self) -> usize {
        SIMULATED_RENAME.with(|c| c.get().map_or(0, |s| s.reserved_calls))
    }
}

#[cfg(test)]
impl Drop for RenameFallbackGuard {
    fn drop(&mut self) {
        SIMULATED_RENAME.with(|c| c.set(self.prev));
    }
}

/// Renames `from` to `to` without replacing an existing file: tries `renameat2(RENAME_NOREPLACE)`, falls back to
/// `hard_link` + `remove_file`, and on file systems that support neither (FAT32/exFAT SD cards without
/// `RENAME_NOREPLACE` and Android's FUSE shared storage) falls back to [`rename_reserving`].
pub(crate) fn rename_noreplace(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        #[cfg(test)]
        let sim_renameat2 = SIMULATED_RENAME.with(|c| c.get().and_then(|s| s.renameat2));
        #[cfg(not(test))]
        let sim_renameat2: Option<i32> = None;

        let res = match sim_renameat2 {
            Some(errno) => Err(io::Error::from_raw_os_error(errno)),
            None => sys_renameat2_noreplace(from, to),
        };
        match res {
            Ok(()) => return Ok(()),
            Err(e) if is_renameat2_unsupported(&e) => {}
            Err(e) => return Err(e),
        }
    }

    #[cfg(test)]
    let sim_hard_link = SIMULATED_RENAME.with(|c| c.get().and_then(|s| s.hard_link));
    #[cfg(not(test))]
    let sim_hard_link: Option<i32> = None;

    let link_res = match sim_hard_link {
        Some(errno) => Err(io::Error::from_raw_os_error(errno)),
        None => std::fs::hard_link(from, to),
    };
    match link_res {
        Ok(()) => std::fs::remove_file(from),
        Err(e) if is_hardlink_unsupported(&e) => {
            #[cfg(test)]
            SIMULATED_RENAME.with(|c| {
                if let Some(mut s) = c.get() {
                    s.reserved_calls += 1;
                    c.set(Some(s));
                }
            });
            rename_reserving(from, to, || {})
        }
        Err(e) => Err(e),
    }
}

/// Reserves `to` atomically with `O_CREAT | O_EXCL` (`create_new(true)`), runs `between`, and renames `from` over that
/// empty placeholder. Used on file systems that support neither `RENAME_NOREPLACE` nor hard links (FAT32/exFAT SD
/// cards and Android's FUSE shared storage). A file that is already there makes the reservation fail with
/// `AlreadyExists`; if anything writes to or replaces the placeholder before the rename, returns `AlreadyExists`
/// without overwriting it; if the rename fails, removes `to` only when it is still our own 0-byte placeholder.
pub(crate) fn rename_reserving(from: &Path, to: &Path, between: impl FnOnce()) -> io::Result<()> {
    let reserved = std::fs::OpenOptions::new().write(true).create_new(true).open(to)?;
    #[cfg(unix)]
    let reserved_id = {
        use std::os::unix::fs::MetadataExt;
        let meta = reserved.metadata()?;
        (meta.dev(), meta.ino())
    };
    let is_our_placeholder = || {
        std::fs::symlink_metadata(to).is_ok_and(|m| {
            #[cfg(unix)]
            let same_inode = {
                use std::os::unix::fs::MetadataExt;
                (m.dev(), m.ino()) == reserved_id
            };
            #[cfg(not(unix))]
            let same_inode = true;
            m.is_file() && m.len() == 0 && same_inode
        })
    };
    between();
    if !is_our_placeholder() {
        drop(reserved);
        return Err(io::Error::from(io::ErrorKind::AlreadyExists));
    }
    drop(reserved);
    std::fs::rename(from, to).inspect_err(|_| {
        // Only the empty placeholder this made goes, never a file that gained content or was replaced.
        if is_our_placeholder() {
            let _ = std::fs::remove_file(to);
        }
    })
}

fn sync_dir(target: &Path) {
    if let Some(dir) = target.parent() {
        if let Ok(d) = std::fs::File::open(dir) {
            let _ = d.sync_all();
        }
    }
}

// --- BIOS ------------------------------------------------------------------------------------------------------

/// One BIOS requirement of pocket-core (`hostsys::SYSTEMS`), and whether a file for it is there.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct BiosNeed {
    pub label: String,
    /// Any one of these, relative to `roms/bios`.
    pub files: Vec<String>,
    /// The file found, if any.
    pub found: Option<String>,
}

impl BiosNeed {
    /// "Missing for Famicom Disk System: disksys.rom" (several: "a, b or c").
    pub fn missing_line(&self) -> Option<String> {
        if self.found.is_some() {
            return None;
        }
        let (last, rest) = self.files.split_last()?;
        let names = if rest.is_empty() { last.clone() } else { format!("{} or {last}", rest.join(", ")) };
        Some(format!("Missing for {}: {names}", self.label))
    }
}

/// Every BIOS requirement, once per console, in hostsys's order.
pub fn bios_report(bios_dir: &Path) -> Vec<BiosNeed> {
    let mut out: Vec<BiosNeed> = Vec::new();
    for s in crate::hostsys::SYSTEMS {
        for b in s.bios {
            if out.iter().any(|n| n.label == b.label) {
                continue;
            }
            let found = b.files.iter().find(|f| bios_dir.join(f).is_file()).map(|f| f.to_string());
            out.push(BiosNeed { label: b.label.to_string(), files: b.files.iter().map(|f| f.to_string()).collect(), found });
        }
    }
    out
}

/// The requirement a file of that name (relative to `roms/bios`) answers, if any.
pub fn bios_for(name: &str) -> Option<&'static str> {
    crate::hostsys::SYSTEMS
        .iter()
        .flat_map(|s| s.bios.iter())
        .find(|b| b.files.iter().any(|f| f.eq_ignore_ascii_case(name)))
        .map(|b| b.label)
}

// --- PortMaster ------------------------------------------------------------------------------------------------

/// An installed port that waits for the player's files.
#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub struct PortNeed {
    pub title: String,
    pub dir: String,
    /// The instructions, as PortMaster has them.
    pub instructions: String,
    /// Where uploads go, as the player knows it: "roms/ports/sprout/assets".
    pub place: String,
}

pub fn ports_needing_files(roots: &Roots) -> Vec<PortNeed> {
    crate::ports::installed_needing_files(&roots.ports)
        .into_iter()
        .filter(|p| crate::port_files::plain_name(&p.dir))
        .map(|p| {
            let e = crate::port_files::expect(&p.instructions, &p.dir);
            // One folder named: there. Several go side by side in the port's own folder.
            let mut place = format!("roms/ports/{}", p.dir);
            if let ([_], Ok(sub)) = (e.folders.as_slice(), crate::port_files::place(&roots.ports.join(&p.dir), &e).strip_prefix(roots.ports.join(&p.dir))) {
                place = format!("{place}/{}", sub.to_string_lossy());
            }
            PortNeed { title: p.title, dir: p.dir, instructions: p.instructions, place }
        })
        .collect()
}
