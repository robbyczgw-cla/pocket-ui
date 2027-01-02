//! Settings → System → About → Report a problem: one zip on the SD card with what a bug report needs, made with one
//! press and attached by the player to an issue on GitHub (docs/user/troubleshooting.md, "Report a problem").
//!
//! - **Where**: `/storage/roms/pocket-ui/reports/report-<date>-<time>.zip` (`POCKETUI_REPORTS` moves it), in the
//!   `pocket-ui/reports` folder of the games share, so it is reachable over file sharing, USB or the card in a computer.
//!   On a single ROCKNIX card with the games on STORAGE, a copy also goes in `/flash/reports` on the FAT drive.
//!   On dArkOS, `/storage` is the port's private `ports/pocket-ui/storage/` folder, so reports land in
//!   `ports/pocket-ui/storage/roms/pocket-ui/reports/`.
//! - **What**: `README.txt` (what is inside, what was left out, where to attach it), `system.txt` (pocket-ui and
//!   pocket-core version and commit, ROCKNIX version, device, kernel, uptime, memory, battery and temperatures, free
//!   space per partition, the last crash), `emulators.txt` (pocket-core's systems, the libretro cores with their
//!   versions where a `.info` names one, ROCKNIX's standalone emulators), `settings/` (pocket-ui's settings files of
//!   [`SETTINGS_FILES`], the Store's list of installed packages) and `logs/` (the end of this boot's `pocket-ui.log`,
//!   which pocket-core and the launcher write into too, `kernel.log`, `sensors.log`, `net.log` (the network programs' journal and the saved networks' names), `crash.log`, pocket-core's last
//!   error, and the same logs of the boot before; plus `logs/portal-last.html`, the last Wi-Fi sign-in page that
//!   ended with "needs a full browser" (what the hotel served), from this start or the one before).
//! - **Privacy**: every file goes through [`Redactor::clean`] before it is packed. What it knows from the Pocket itself
//!   ([`known_secrets`]: Wi-Fi names and passwords, the RetroAchievements account, the Tailscale and system host
//!   names, the file sharing and SSH passwords) and the library's game names go first, then patterns catch what
//!   it can't know (addresses, MACs, e-mail addresses, Tailscale keys and names, Syncthing device IDs, user names in
//!   paths, `key=value` pairs of passwords and tokens, game paths). Game names become the system and a short code
//!   ([`game_code`]), the same for the same game, so a log can still be followed; the player names the game in the
//!   report if it matters. Nothing is sent anywhere: the player decides what to attach.
//! - **Cost**: about a megabyte of text read, cleaned and packed on a thread of its own (`app_report`), never on the
//!   UI thread; the zip is a few hundred KB.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::time::Duration;

pub use crate::screenshot::Stamp;
pub use crate::report_redact::{game_code, GameName, Redactor};

/// Where reports go when `POCKETUI_REPORTS` doesn't say: in `pocket-ui/reports` of the games share.
pub const DEFAULT_DIR: &str = "/storage/roms/pocket-ui/reports";
/// The folder as the player finds it in the games share (and on a second games card).
pub const SHARE_FOLDER: &str = "pocket-ui/reports";
/// Where ROCKNIX (and `games-card.sh`) mounts the games card in the second slot. A report also goes in its
/// `pocket-ui/reports` folder: with an ArkOS card read in place `/storage/roms` is the internal storage, which a
/// computer can't read.
pub const GAMES_CARD: &str = "/storage/games-external";

/// pocket-ui's settings files that go in as they are (after cleaning). Not the library, recents, history,
/// favorites, Curator or sync files (game names and play habits), not the accounts (`retroachievements.json`,
/// `tailscale.json`, `web/`, `share/`, `remote/`).
pub const SETTINGS_FILES: &[&str] = &[
    "settings.json",
    "sleep.json",
    "sounds.json",
    "haptics.json",
    "leds.json",
    "performance.json",
    "display.json",
    "night-light.json",
    "storage.json",
    "players.json",
    "fallback.json",
    "pixelpath.json",
];

/// How much of each log goes in, from its end.
const UI_LOG_TAIL: u64 = 384 * 1024;
const KERNEL_TAIL: u64 = 192 * 1024;
/// The network daemons' log: a few lines a minute, the saved networks' names at the top.
const NET_TAIL: u64 = 128 * 1024;
const PREVIOUS_NET_TAIL: u64 = 64 * 1024;
const SENSORS_TAIL: u64 = 48 * 1024;
const CRASH_TAIL: u64 = 64 * 1024;
const PREVIOUS_UI_TAIL: u64 = 128 * 1024;
const PREVIOUS_KERNEL_TAIL: u64 = 64 * 1024;
const PREVIOUS_SENSORS_TAIL: u64 = 16 * 1024;
/// The whole shutdown log fits (its cap is 128 KB, `shutdown_log::CAP`); the last of it is what matters.
const SHUTDOWN_TAIL: u64 = 64 * 1024;
/// `pocket-core --version` gets this long.
const VERSION_WAIT: Duration = Duration::from_secs(2);

// ---- what the player sees ------------------------------------------------------------------------------------

/// The About page's row.
pub const ROW: &str = "Report a problem";
/// Under the rows while the row is selected.
pub const ROW_HELP: &str = concat!("Saves a file with the logs and settings that help find a problem. Attach it to a GitHub issue or mail it to ", contact_address!(), ".");
pub const WRITING: &str = "Writing the report\u{2026}";
pub const SAVED_TITLE: &str = "Report saved";
pub const FAILED_TITLE: &str = "Report not saved";
/// Where the file is, under its name.
pub const WHERE: &str = "In the pocket-ui/reports folder of the games share (roms/pocket-ui/reports on the SD card).";
/// The same with a copy on the games card in the second slot ([`Saved::on_card`]): the place a computer can read.
pub const WHERE_CARD: &str = "On the games card in the second slot, in its pocket-ui/reports folder: put that card in a computer to copy it. A copy stays in roms/pocket-ui/reports.";
/// Where to find a copy on the PC-readable partition of the system card.
pub const WHERE_FLASH: &str = "In the reports folder on the ROCKNIX drive. Power off and plug the system card into your computer.";
pub const ATTACH: &str = concat!("Attach this file to a GitHub issue or mail it to ", contact_address!(), ".");
/// What [`Redactor`] takes out, in the player's words.
pub const LEFT_OUT: &str = "Left out: Wi-Fi names and passwords, network addresses, Tailscale, RetroAchievements and sync details, passwords and tokens. Game names are replaced by a short code, so name the game in your report if it matters.";

/// Why the zip could not be written.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Failure {
    /// No room on the card (ENOSPC, EDQUOT).
    Full,
    /// The card or folder can't be written (EROFS, EACCES, EPERM).
    ReadOnly,
    Other(String),
}

impl Failure {
    pub fn from_io(e: &std::io::Error) -> Failure {
        match e.raw_os_error() {
            Some(libc::ENOSPC | libc::EDQUOT) => Failure::Full,
            Some(libc::EROFS | libc::EACCES | libc::EPERM) => Failure::ReadOnly,
            _ => Failure::Other(e.to_string()),
        }
    }

    /// One or two plain sentences for the sheet.
    pub fn message(&self) -> String {
        match self {
            Failure::Full => "The SD card is full. Make some room, for example by deleting old screenshots, and try again.".into(),
            Failure::ReadOnly => "The SD card can't be written to right now. Restart the Pocket and try again.".into(),
            Failure::Other(e) => format!("Something went wrong while writing it ({e}). Try again after a restart."),
        }
    }
}

/// A written report.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Saved {
    pub path: PathBuf,
    /// `report-2026-10-26-140507.zip`.
    pub name: String,
    pub bytes: u64,
    /// A copy went into the games card's `reports` folder ([`Sources::card_dir`]).
    pub on_card: bool,
    /// A copy went into the ROCKNIX drive's `reports` folder.
    pub on_flash: bool,
}

impl Saved {
    /// The line under the name: where to find the file.
    pub fn where_text(&self) -> &'static str {
        if self.on_card { WHERE_CARD } else if self.on_flash { WHERE_FLASH } else { WHERE }
    }
}

// ---- where things are -----------------------------------------------------------------------------------------

/// Where the report reads from and writes to; tests point these at a folder.
#[derive(Debug, Clone)]
pub struct Sources {
    /// pocket-ui's data folder (`/storage/.config/pocket-ui`): settings, `logs/`, `crash.log`, the accounts.
    pub data_dir: PathBuf,
    /// The log in RAM (`/var/log/pocket-ui.log`), for when the card copy is missing.
    pub live_log: PathBuf,
    /// The system's root: `etc/os-release`, `proc/…`, `sys/…`, `usr/bin`, `usr/lib/libretro`, `tmp/…`.
    pub root: PathBuf,
    /// `/storage`: ROCKNIX's `system.cfg`, NetworkManager's profiles, `cores/`.
    pub storage: PathBuf,
    pub battery: PathBuf,
    pub pocket_core: PathBuf,
    pub out_dir: PathBuf,
    /// The games card's `reports` folder when a second card is mounted on another file system than `out_dir`
    /// ([`games_card_reports`]); the zip goes there too.
    pub card_dir: Option<PathBuf>,
    /// PipeWire's `pactl`, for the codec of Bluetooth headphones in system.txt; `None` where there is none (the Brick).
    pub pactl: Option<PathBuf>,
    /// The card's own `pocket-ui/logs` where a start script on the card runs pocket-ui (`POCKETUI_BRICK_CARD`: BaseOS, the
    /// standalone Brick): its `boot.log` (the start, sound, Wi-Fi, HDMI) and `bluetooth.log` ([`CARD_LOGS`]).
    pub card_logs: Option<PathBuf>,
}

/// The card's start-script logs (`Sources::card_logs`), each with its `.old` half: name and how much from its end.
/// A tester's BaseOS report of 20.12.2026 had neither, so a Bluetooth that would not start could not be read from it.
pub const CARD_LOGS: [(&str, u64); 2] = [("boot.log", 192 * 1024), ("bluetooth.log", 64 * 1024)];

/// `<card>/logs` from the start script's `POCKETUI_BRICK_CARD` (empty or unset: no card logs).
pub fn card_logs_dir(card: Option<std::ffi::OsString>) -> Option<PathBuf> {
    card.filter(|v| !v.is_empty()).map(|c| PathBuf::from(c).join("logs"))
}

/// `<card>/reports` when `card` is a mount point in `mounts` (the text of `/proc/mounts`) and not the file system
/// `out_dir` is on (with ROCKNIX's own automount the games share already is the card).
pub fn games_card_reports(mounts: &str, card: &Path, out_dir: &Path) -> Option<PathBuf> {
    use std::os::unix::fs::MetadataExt;
    let want = card.to_string_lossy();
    let mounted = mounts.lines().any(|l| l.split_whitespace().nth(1).is_some_and(|mp| mp.replace("\\040", " ") == want));
    if !mounted {
        return None;
    }
    let card_dev = std::fs::metadata(card).ok()?.dev();
    // The nearest folder of out_dir that exists (reports/ may not be made yet).
    let out_dev = out_dir.ancestors().find_map(|a| std::fs::metadata(a).ok()).map(|m| m.dev());
    (out_dev != Some(card_dev)).then(|| card.join(SHARE_FOLDER))
}

impl Sources {
    pub fn system(data_dir: &Path, pocket_core: &Path) -> Sources {
        let out_dir: PathBuf = std::env::var_os("POCKETUI_REPORTS").map_or_else(|| DEFAULT_DIR.into(), PathBuf::from);
        Sources {
            data_dir: data_dir.to_path_buf(),
            live_log: std::env::var_os("POCKETUI_LOG").map_or_else(|| "/var/log/pocket-ui.log".into(), PathBuf::from),
            root: "/".into(),
            storage: "/storage".into(),
            battery: crate::battery::dir(),
            pocket_core: pocket_core.to_path_buf(),
            out_dir: out_dir.clone(),
            card_dir: games_card_reports(&std::fs::read_to_string("/proc/mounts").unwrap_or_default(), Path::new(GAMES_CARD), &out_dir),
            pactl: pactl_here(),
            card_logs: card_logs_dir(std::env::var_os("POCKETUI_BRICK_CARD")),
        }
    }

    fn sys(&self, path: &str) -> PathBuf {
        self.root.join(path.trim_start_matches('/'))
    }

    fn flash_reports(&self) -> Option<PathBuf> {
        if !cfg!(target_os = "linux") || self.card_dir.is_some() || self.out_dir != self.storage.join("roms").join(SHARE_FOLDER) {
            return None;
        }
        let os = std::fs::read_to_string(self.sys("/etc/os-release")).ok()?;
        let name = crate::update::os_release_field(&os, "OS_NAME").or_else(|| crate::update::os_release_field(&os, "NAME"));
        if name.as_deref() != Some("ROCKNIX") {
            return None;
        }
        let mounts = std::fs::read_to_string(self.sys("/proc/mounts")).ok()?;
        let mount_at = |point: &str| mounts.lines().rev().find_map(|line| {
            let mut fields = line.split_whitespace();
            let (dev, dir, fs) = (fields.next()?, fields.next()?, fields.next()?);
            (dir == point).then_some((dev, fs))
        });
        let (_, boot_fs) = mount_at("/flash")?;
        let storage = mount_at("/storage")?;
        if boot_fs != "vfat" || storage.1 != "ext4" || mount_at("/storage/roms").is_some_and(|roms| roms != storage) {
            return None;
        }
        let card = crate::games_card::card_of(&mounts, |dev| self.root.join(dev.strip_prefix("/").unwrap_or(dev)).exists());
        (!matches!(card, crate::games_card::Card::In(_))).then(|| self.sys("/flash/reports"))
    }

    fn system_cfg(&self) -> PathBuf {
        self.storage.join(".config/system/configs/system.cfg")
    }

    fn nm_profiles(&self) -> PathBuf {
        self.storage.join(".config/NetworkManager/system-connections")
    }

    fn core_dirs(&self) -> [(PathBuf, &'static str); 3] {
        [(self.storage.join("cores"), "from the Store"), (self.sys("usr/lib/libretro"), "ROCKNIX"), (self.sys("tmp/cores"), "ROCKNIX")]
    }
}

// ---- the report -------------------------------------------------------------------------------------------------

/// `report-2026-10-26-164007.zip`: the date and time on the Pocket's clock (local, as the screenshots' names), so the
/// player finds it by the time they made it.
pub fn file_name(local: &Stamp) -> String {
    format!("report-{:04}-{:02}-{:02}-{:02}{:02}{:02}.zip", local.year, local.month, local.day, local.hour, local.min, local.sec)
}

/// Collects, cleans and packs everything, and writes the zip into `src.out_dir` (through a temporary file, so a full
/// card leaves no half zip behind). `now` is the Unix time (UTC in system.txt, as the logs), `local` the same moment
/// on the Pocket's clock ([`Stamp::at`]).
pub fn write(src: &Sources, games: &[GameName], now: u64, local: &Stamp) -> Result<Saved, Failure> {
    write_kept(src, games, now, local).map(|(saved, _)| saved)
}

/// [`write`], and the zip's bytes as they were saved: kept in memory for "Download on phone" (`report_share`), which
/// offers exactly them and never reads the card.
pub fn write_kept(src: &Sources, games: &[GameName], now: u64, local: &Stamp) -> Result<(Saved, Vec<u8>), Failure> {
    let entries = entries(src, games, now, local);
    let bytes = zip(&entries, local);
    let name = file_name(local);
    let path = save_into(&src.out_dir, &name, &bytes).map_err(|e| Failure::from_io(&e))?;
    // The copy on the games card is a help, not the report: a card that can't take it leaves the saved one as it is.
    let on_card = src.card_dir.as_ref().is_some_and(|dir| match save_into(dir, &name, &bytes) {
        Ok(_) => true,
        Err(e) => {
            eprintln!("report: no copy on the games card ({}): {e}", dir.display());
            false
        }
    });
    let on_flash = src.flash_reports().is_some_and(|dir| {
        let save = || save_into(&dir, &name, &bytes);
        let result = if src.root == Path::new("/") { crate::fsutil::with_writable_flash(save) } else { save() };
        match result {
            Ok(_) => true,
            Err(e) => {
                eprintln!("report: no copy on the ROCKNIX drive: {e}");
                false
            }
        }
    });
    Ok((Saved { path, name, bytes: bytes.len() as u64, on_card, on_flash }, bytes))
}

/// Writes `bytes` as `dir/name` through a temporary file inside a symlink-pinned directory descriptor, so a full
/// card leaves no half zip behind and a symlink at `<roms>`, `pocket-ui` or `reports` can never redirect the write
/// outside the target root.
fn save_into(dir: &Path, name: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    if name.is_empty() || name == "." || name == ".." || name.contains('/') || name.contains('\0') {
        return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput));
    }
    #[cfg(unix)]
    {
        save_into_unix(dir, name, bytes)
    }
    #[cfg(not(unix))]
    {
        if std::fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(std::io::Error::from(std::io::ErrorKind::InvalidInput));
        }
        std::fs::create_dir_all(dir)?;
        let path = dir.join(name);
        crate::fsutil::write_atomic(&path, bytes)?;
        Ok(path)
    }
}

#[cfg(unix)]
fn save_into_unix(dir: &Path, name: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    use std::ffi::{CString, OsStr};
    use std::os::unix::ffi::OsStrExt;
    use std::os::unix::fs::OpenOptionsExt;
    use std::os::unix::io::{AsRawFd, FromRawFd};

    // Pin the parent root and walk/create the managed tail components with O_NOFOLLOW so neither `pocket-ui` nor
    // `reports` (nor the anchor itself) can escape through a symlink.
    let (anchor, segments): (&Path, Vec<&OsStr>) = match (dir.parent(), dir.file_name()) {
        (Some(parent), Some(leaf))
            if leaf == OsStr::new("reports") && parent.file_name() == Some(OsStr::new("pocket-ui")) =>
        {
            match parent.parent() {
                Some(root) if !root.as_os_str().is_empty() => (root, vec![OsStr::new("pocket-ui"), leaf]),
                _ => (parent, vec![leaf]),
            }
        }
        (Some(parent), Some(leaf)) if !parent.as_os_str().is_empty() => (parent, vec![leaf]),
        _ => (dir, Vec::new()),
    };

    if matches!(std::fs::symlink_metadata(anchor), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
        std::fs::create_dir_all(anchor)?;
    }

    let mut dir_fd = std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC)
        .open(anchor)?;

    for seg in segments {
        let c_seg = CString::new(seg.as_bytes()).map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
        // SAFETY: dir_fd is an open directory FD and c_seg is a NUL-terminated component name.
        if unsafe { libc::mkdirat(dir_fd.as_raw_fd(), c_seg.as_ptr(), 0o755) } != 0 {
            let err = std::io::Error::last_os_error();
            if err.kind() != std::io::ErrorKind::AlreadyExists {
                return Err(err);
            }
        }
        // SAFETY: dir_fd is an open directory FD; O_DIRECTORY | O_NOFOLLOW rejects symlinks and non-directories without TOCTOU.
        let next = unsafe {
            libc::openat(
                dir_fd.as_raw_fd(),
                c_seg.as_ptr(),
                libc::O_RDONLY | libc::O_DIRECTORY | libc::O_NOFOLLOW | libc::O_CLOEXEC,
            )
        };
        if next < 0 {
            return Err(std::io::Error::last_os_error());
        }
        // SAFETY: next is a newly opened owned FD.
        dir_fd = unsafe { std::fs::File::from_raw_fd(next) };
    }

    static REPORT_TMP_SEQ: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);
    let c_final = CString::new(name.as_bytes()).map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
    let mut tmp_name = None;
    let mut tmp_file = None;
    let mut last_err = std::io::Error::from(std::io::ErrorKind::AlreadyExists);
    for _ in 0..16 {
        let seq = REPORT_TMP_SEQ.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        let candidate = format!("{name}.{}-{seq}.tmp", std::process::id());
        let c_tmp = CString::new(candidate.as_bytes()).map_err(|_| std::io::Error::from(std::io::ErrorKind::InvalidInput))?;
        // SAFETY: dir_fd is an open directory FD; O_CREAT | O_EXCL | O_NOFOLLOW creates a fresh file inside dir_fd only.
        let fd = unsafe {
            libc::openat(
                dir_fd.as_raw_fd(),
                c_tmp.as_ptr(),
                libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                0o644,
            )
        };
        if fd >= 0 {
            // SAFETY: fd is a newly opened owned FD.
            tmp_file = Some(unsafe { std::fs::File::from_raw_fd(fd) });
            tmp_name = Some(c_tmp);
            break;
        }
        let err = std::io::Error::last_os_error();
        if err.kind() != std::io::ErrorKind::AlreadyExists {
            return Err(err);
        }
        last_err = err;
    }
    let (mut file, c_tmp) = match (tmp_file, tmp_name) {
        (Some(f), Some(n)) => (f, n),
        _ => return Err(last_err),
    };

    let write_res = (|| -> std::io::Result<()> {
        file.write_all(bytes)?;
        file.sync_all()?;
        drop(file);
        // SAFETY: dir_fd is an open directory FD; both names are single components inside it.
        if unsafe { libc::renameat(dir_fd.as_raw_fd(), c_tmp.as_ptr(), dir_fd.as_raw_fd(), c_final.as_ptr()) } != 0 {
            return Err(std::io::Error::last_os_error());
        }
        Ok(())
    })();
    if let Err(e) = write_res {
        // SAFETY: best-effort cleanup of our own temporary file inside dir_fd.
        unsafe { libc::unlinkat(dir_fd.as_raw_fd(), c_tmp.as_ptr(), 0) };
        return Err(e);
    }
    let _ = dir_fd.sync_all();
    Ok(dir.join(name))
}

/// The zip's files, cleaned, in order: README.txt first.
pub fn entries(src: &Sources, games: &[GameName], now: u64, local: &Stamp) -> Vec<(String, Vec<u8>)> {
    let redactor = Redactor::new(known_secrets(src), games);
    let mut files: Vec<(String, String)> = Vec::new();
    let mut missing: Vec<&str> = Vec::new();
    files.push(("system.txt".into(), system_txt(src, now)));
    files.push(("emulators.txt".into(), emulators_txt(src)));
    for name in SETTINGS_FILES {
        if let Ok(text) = std::fs::read_to_string(src.data_dir.join(name)) {
            files.push((format!("settings/{name}"), text));
        }
    }
    if let Ok(text) = std::fs::read_to_string(src.data_dir.join("store/installed.json")) {
        files.push(("settings/store-installed.json".into(), text));
    }

    let logs = src.data_dir.join(crate::logs::DIR_NAME);
    match tail_with_old(&logs.join(crate::logs::UI_LOG), UI_LOG_TAIL).or_else(|| tail(&src.live_log, UI_LOG_TAIL)) {
        Some(t) => files.push(("logs/pocket-ui.log".into(), t)),
        None => missing.push("pocket-ui.log"),
    }
    for (name, cap) in [(crate::logs::KERNEL_LOG, KERNEL_TAIL), (crate::logs::SENSORS_LOG, SENSORS_TAIL), (crate::logs::NET_LOG, NET_TAIL)] {
        match tail_with_old(&logs.join(name), cap) {
            Some(t) => files.push((format!("logs/{name}"), t)),
            None => missing.push(name),
        }
    }
    // Every start writes its RTC line there, so it is nearly always present; the power offs of this boot are in it too.
    if let Some(t) = tail_with_old(&logs.join(crate::logs::SHUTDOWN_LOG), SHUTDOWN_TAIL) {
        files.push((format!("logs/{}", crate::logs::SHUTDOWN_LOG), t));
    }
    match tail(&src.data_dir.join(crate::crash::LOG_FILE), CRASH_TAIL) {
        Some(t) => files.push(("logs/crash.log".into(), t)),
        None => missing.push("crash.log (no crash recorded)"),
    }
    if let Some(t) = tail(&src.sys("tmp/pocket-core.error"), CRASH_TAIL) {
        files.push(("logs/pocket-core.error".into(), t));
    }
    // The sign-in page the helper couldn't do, saved when it gave up (`logs::save_portal_page`): what the hotel
    // served, so the next report can show it.
    if let Ok(t) = std::fs::read_to_string(logs.join(crate::logs::PORTAL_LAST)) {
        files.push((format!("logs/{}", crate::logs::PORTAL_LAST), t));
    }
    // The card's start script's own logs (BaseOS, the Brick): what happened before pocket-ui ran and Bluetooth's every step.
    if let Some(card_logs) = &src.card_logs {
        for (name, cap) in CARD_LOGS {
            match tail_with_old(&card_logs.join(name), cap) {
                Some(t) => files.push((format!("logs/{name}"), t)),
                None => missing.push(name),
            }
        }
    }
    // The two starts before this one (the logger keeps three in all): a Power off that came back on shows in both.
    for (prev, folder) in previous_boots(&logs).into_iter().zip(["previous-boot", "boot-before-that"]) {
        for (name, cap) in [(crate::logs::UI_LOG, PREVIOUS_UI_TAIL), (crate::logs::KERNEL_LOG, PREVIOUS_KERNEL_TAIL), (crate::logs::SENSORS_LOG, PREVIOUS_SENSORS_TAIL), (crate::logs::NET_LOG, PREVIOUS_NET_TAIL), (crate::logs::SHUTDOWN_LOG, SHUTDOWN_TAIL)] {
            if let Some(t) = tail_with_old(&prev.join(name), cap) {
                files.push((format!("logs/{folder}/{name}"), t));
            }
        }
        if let Ok(t) = std::fs::read_to_string(prev.join(crate::logs::PORTAL_LAST)) {
            files.push((format!("logs/{folder}/{}", crate::logs::PORTAL_LAST), t));
        }
    }

    let clean = |name: &str, text: &str| if name == "system.txt" { redactor.clean_around(text, &own_lines(src)) } else { redactor.clean(text) };
    let mut out: Vec<(String, Vec<u8>)> = files.into_iter().map(|(n, t)| { let t = clean(&n, &t).into_bytes(); (n, t) }).collect();
    // README.txt is pocket-ui's own text (the template, the files' names and sizes, the fixed "not found" lines, the
    // version and time): nothing in it comes from the player, so it is not cleaned. Cleaning it took "wifi" out of
    // its own "[wifi-name]" when a network profile was called "wifi".
    let readme = readme(now, local, &out, &missing);
    out.insert(0, ("README.txt".into(), readme.into_bytes()));
    out
}

fn readme(now: u64, local: &Stamp, files: &[(String, Vec<u8>)], missing: &[&str]) -> String {
    let mut list = String::new();
    for (name, bytes) in files {
        let what = match name.as_str() {
            "system.txt" => "versions, device, uptime, battery, temperatures, free space, the last crash",
            "emulators.txt" => "the cores and emulators on this Pocket",
            n if n.starts_with("settings/") => "a settings file of pocket-ui",
            "logs/portal-last.html" => "the last Wi-Fi sign-in page that needed a full browser",
            n if n.ends_with("/portal-last.html") => "the sign-in page of that start that needed a full browser",
            n if n.starts_with("logs/previous-boot/") => "the end of the same log from the start before",
            n if n.starts_with("logs/boot-before-that/") => "the end of the same log from the start before that",
            "logs/pocket-ui.log" => "the end of the log of pocket-ui, pocket-core and the launcher",
            "logs/kernel.log" => "the end of the system's own log",
            "logs/sensors.log" => "temperatures, clocks, fan and battery every 5 seconds",
            "logs/net.log" => "what the network programs said (Wi-Fi, Tailscale) and the names of the saved networks",
            "logs/crash.log" => "one line for each crash or unexpected shutdown",
            "logs/shutdown.log" => "each power off or restart: which one, the clock alarm, the command and how it ended",
            "logs/pocket-core.error" => "why the last game stopped",
            "logs/boot.log" => "the card's start log: the start, sound, Wi-Fi and TV output before and around pocket-ui",
            "logs/bluetooth.log" => "every step of Bluetooth's start and stop, with the reason when it did not start",
            _ => "",
        };
        list.push_str(&format!("  {name:<40} {:>8}  {what}\n", size_text(bytes.len() as u64)));
    }
    let missing = if missing.is_empty() { "  (nothing)\n".to_string() } else { missing.iter().map(|m| format!("  {m}\n")).collect() };
    include_str!("../assets/report-readme.txt")
        .replace("{contact}", crate::CONTACT)
        .replace("{when}", &format!(
            "{:04}-{:02}-{:02} {:02}:{:02}:{:02} on the Pocket's clock ({}, the time in the logs)",
            local.year,
            local.month,
            local.day,
            local.hour,
            local.min,
            local.sec,
            crate::crash::timestamp(now)
        ))
        .replace("{version}", crate::update::app_version())
        .replace("{files}", list.trim_end_matches('\n'))
        .replace("{missing}", missing.trim_end_matches('\n'))
}

fn size_text(bytes: u64) -> String {
    if bytes >= 1024 {
        format!("{} KB", bytes.div_ceil(1024))
    } else {
        format!("{bytes} B")
    }
}

/// The `boot-…` folders, newest first (`logs::begin_boot` names them by the boot's date and time).
fn previous_boots(logs: &Path) -> Vec<PathBuf> {
    let Ok(dir) = std::fs::read_dir(logs) else { return Vec::new() };
    let mut boots: Vec<PathBuf> = dir
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().starts_with("boot-") && e.path().is_dir())
        .map(|e| e.path())
        .collect();
    // "boot-<n>-<date>-<time>": the sequence number decides, as a number.
    boots.sort_by_key(|p| std::cmp::Reverse(p.file_name().and_then(|n| n.to_str()?.split('-').nth(1)?.parse::<u64>().ok()).unwrap_or(0)));
    boots
}

/// The last `cap` bytes of a file, from the start of a line; None when it is missing or empty.
pub(crate) fn tail(path: &Path, cap: u64) -> Option<String> {
    let mut f = std::fs::File::open(path).ok()?;
    let len = f.metadata().ok()?.len();
    let from = len.saturating_sub(cap);
    f.seek(SeekFrom::Start(from)).ok()?;
    let mut buf = Vec::with_capacity((len - from) as usize);
    f.take(cap).read_to_end(&mut buf).ok()?;
    let mut text = String::from_utf8_lossy(&buf).into_owned();
    if from > 0 {
        // The first line is cut: it starts after the next line break.
        let at = text.find('\n').map_or(text.len(), |i| i + 1);
        text.replace_range(..at, "");
    }
    (!text.trim().is_empty()).then_some(text)
}

/// [`tail`] of a log of `logs::Rolling`, with the end of its `.old` half before it when the current half is shorter.
fn tail_with_old(path: &Path, cap: u64) -> Option<String> {
    let now = tail(path, cap);
    let have = now.as_ref().map_or(0, |t| t.len() as u64);
    if have + 1024 >= cap {
        return now;
    }
    let mut old_name = path.as_os_str().to_owned();
    old_name.push(".old");
    match (tail(Path::new(&old_name), cap - have), now) {
        (Some(old), Some(now)) => Some(old + &now),
        (old, now) => now.or(old),
    }
}

fn read_trim(path: &Path) -> Option<String> {
    let s = std::fs::read_to_string(path).ok()?;
    let s = s.trim_matches(|c: char| c.is_whitespace() || c == '\0').to_string();
    (!s.is_empty()).then_some(s)
}

/// `pocket-core --version`, or why there is none; never waits longer than [`VERSION_WAIT`].
fn pocket_core_version(bin: &Path) -> String {
    match crate::proc::run_with_timeout(std::process::Command::new(bin).arg("--version"), VERSION_WAIT) {
        Ok(out) => String::from_utf8_lossy(&out.stdout).lines().next().map_or_else(|| "no answer".into(), |l| l.trim().to_string()),
        Err(e) if e.kind() == std::io::ErrorKind::TimedOut => "did not answer".into(),
        Err(_) => "not found".into(),
    }
}

/// "2 h 13 min" for seconds.
fn duration_text(secs: u64) -> String {
    let (d, h, m) = (secs / 86_400, secs % 86_400 / 3600, secs % 3600 / 60);
    match (d, h) {
        (0, 0) => format!("{m} min"),
        (0, _) => format!("{h} h {m} min"),
        _ => format!("{d} d {h} h {m} min"),
    }
}

fn gb(bytes: f64) -> String {
    format!("{:.1} GB", bytes / 1e9)
}

/// Free and total bytes of the file system at `path`, and whether it is read-only.
fn statvfs(path: &Path) -> Option<(f64, f64, bool)> {
    use std::os::unix::ffi::OsStrExt;
    let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    // SAFETY: statvfs only writes into the provided struct.
    if unsafe { libc::statvfs(c_path.as_ptr(), &mut st) } != 0 {
        return None;
    }
    let frsize = st.f_frsize as f64;
    Some((st.f_bavail as f64 * frsize, st.f_blocks as f64 * frsize, st.f_flag & libc::ST_RDONLY != 0))
}

/// The partitions worth knowing about from `/proc/mounts`: the system, the boot partition, the storage, RAM and
/// any card or stick (its label hidden: it may be a name).
fn free_space_lines(src: &Sources) -> Vec<String> {
    let mounts = std::fs::read_to_string(src.sys("proc/mounts")).unwrap_or_default();
    let mut out = Vec::new();
    let mut media = 0;
    let mut seen = std::collections::HashSet::new();
    for line in mounts.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        let (Some(mp), Some(fs)) = (f.get(1), f.get(2)) else { continue };
        let mp = mp.replace("\\040", " ");
        let shown = match mp.as_str() {
            "/" | "/flash" | "/storage" | "/tmp" | "/var" => mp.clone(),
            m if m.starts_with("/storage/") => mp.clone(),
            m if m.starts_with("/var/media/") || m.starts_with("/media/") || m.starts_with("/run/media/") => {
                media += 1;
                format!("removable card or stick {media}")
            }
            _ => continue,
        };
        if !seen.insert(mp.clone()) {
            continue;
        }
        let Some((free, total, ro)) = statvfs(&src.sys(&mp)) else { continue };
        out.push(format!("{shown} = {} free of {}, {fs}{}", gb(free), gb(total), if ro { ", read-only" } else { "" }));
    }
    if out.is_empty() {
        out.push("unknown = /proc/mounts could not be read".into());
    }
    out
}

/// `MemTotal` and `MemAvailable` of `/proc/meminfo`.
fn memory_line(src: &Sources) -> String {
    let info = std::fs::read_to_string(src.sys("proc/meminfo")).unwrap_or_default();
    let kb = |key: &str| info.lines().find(|l| l.starts_with(key)).and_then(|l| l.split_whitespace().nth(1)?.parse::<f64>().ok());
    match (kb("MemAvailable:"), kb("MemTotal:")) {
        (Some(a), Some(t)) => format!("{} available of {}", gb(a * 1024.0), gb(t * 1024.0)),
        _ => "unknown".into(),
    }
}

/// system.txt's line about this build, all of it our own words: which version, from which commit.
fn version_line() -> String {
    format!("pocket_ui = {} (commit {})", crate::update::app_version(), option_env!("POCKETUI_COMMIT").unwrap_or("not recorded, a build of its own"))
}

/// system.txt's lines whose numbers are ours, as [`system_txt`] writes them and in its order: this build's version and commit,
/// pocket-core's when it is this very build's, and the BaseOS version the system names. The cleaning leaves these alone, once
/// each and nowhere else.
fn own_lines(src: &Sources) -> Vec<String> {
    let mut own = vec![version_line(), format!("pocket_core = pocket-core {}", crate::update::app_version())];
    own.extend(crate::update::system::version_at(&src.root).filter(|v| crate::report_redact::own_version_shape(v)).map(|v| format!("baseos = {v}")));
    own
}

fn system_txt(src: &Sources, now: u64) -> String {
    let mut s = String::new();
    let mut kv = |k: &str, v: &str| s.push_str(&format!("{k} = {v}\n"));
    kv("report_made", &crate::crash::timestamp(now));
    s.push_str(&version_line());
    s.push('\n');
    let mut kv = |k: &str, v: &str| s.push_str(&format!("{k} = {v}\n"));
    kv("build", if crate::update::release_build() { "release" } else { "development" });
    kv("pocket_core", &pocket_core_version(&src.pocket_core));
    if let Some(version) = crate::update::system::version_at(&src.root) {
        kv("baseos", &version);
    }
    let os = std::fs::read_to_string(src.sys("etc/os-release")).unwrap_or_default();
    // ROCKNIX's os-release has OS_NAME and OS_VERSION (and no NAME or VERSION); other systems the standard keys.
    let os_value = |keys: [&str; 2]| keys.iter().find_map(|k| crate::update::os_release_field(&os, k)).filter(|v| !v.is_empty());
    kv("rocknix", &match (os_value(["OS_NAME", "NAME"]), os_value(["OS_VERSION", "VERSION"])) {
        (Some(n), Some(v)) => format!("{n} {v}"),
        (None, Some(v)) => v,
        (Some(n), None) => format!("{n}, version unknown"),
        (None, None) if os.trim().is_empty() => "unknown (no /etc/os-release)".into(),
        (None, None) => "unknown (no name or version in /etc/os-release)".into(),
    });
    kv("device", &read_trim(&src.sys("proc/device-tree/model")).unwrap_or_else(|| "unknown".into()));
    // pocket-ui's own view of it (`device`, docs/DEVICES.md): the Mini V2 it is tested on, an experimental sibling, or
    // unknown. A report from an experimental device says so at once.
    let profile = crate::device::current();
    kv("device_profile", &profile.model.map_or_else(|| "unknown to pocket-ui".to_string(), |m| format!("{}, {}", m.name(), if m.experimental() { "experimental" } else { "tested" })));
    kv("kernel", &read_trim(&src.sys("proc/sys/kernel/osrelease")).unwrap_or_else(|| "unknown".into()));
    let up = read_trim(&src.sys("proc/uptime")).and_then(|u| u.split_whitespace().next()?.parse::<f64>().ok());
    kv("uptime", &up.map_or_else(|| "unknown".into(), |u| format!("{} ({} s)", duration_text(u as u64), u as u64)));
    kv("memory", &memory_line(src));
    kv("sensors", crate::logs::sensors_line(&src.root, &src.battery, now, up.unwrap_or(0.0)).trim_end());
    let last_crash = std::fs::read_to_string(src.data_dir.join(crate::crash::LOG_FILE)).ok().and_then(|t| t.lines().rev().find(|l| !l.trim().is_empty()).map(str::to_string));
    kv("last_crash", last_crash.as_deref().unwrap_or("none recorded"));
    kv("last_crash_notice", if src.data_dir.join(crate::crash::MARKER_FILE).exists() { "waiting to be shown" } else { "none" });
    // The "Last restart" code a tester may have pasted already (`restart_code`), with what it means.
    kv("last_restart", &crate::restart_code::shown(now).or_else(|| crate::restart_code::last(&src.data_dir, now)).map_or_else(|| "none in the last 30 days".to_string(), |r| r.log_line()));
    s.push_str("\n[bluetooth_audio]\n");
    for l in bluetooth_audio_lines(src) {
        s.push_str(&l);
        s.push('\n');
    }
    let codec = codec_audio_lines(src);
    if !codec.is_empty() {
        s.push_str("\n[codec_audio]\n");
        for l in codec {
            s.push_str(&l);
            s.push('\n');
        }
    }
    s.push_str("\n[free_space]\n");
    for l in free_space_lines(src) {
        s.push_str(&l);
        s.push('\n');
    }
    s.push_str("\n[os_release]\n");
    s.push_str(if os.trim().is_empty() { "(missing)\n" } else { &os }); #[cfg(feature = "brick")] s.push_str(&crate::brick_profile::report_section(&src.sys("proc/bus/input/devices")));
    s
}

/// PipeWire's `pactl`; the Brick has none of its own (BlueALSA).
fn pactl_here() -> Option<PathBuf> {
    #[cfg(feature = "brick")]
    if crate::device::brick() {
        return None;
    }
    ["/usr/bin/pactl", "/bin/pactl"].iter().map(PathBuf::from).find(|p| p.exists())
}

/// The codec and profile PipeWire plays Bluetooth headphones with (`bt_latency::report_lines`): a report about sound
/// coming late shows at once whether LDAC or AAC was chosen. No address, no device name.
fn bluetooth_audio_lines(src: &Sources) -> Vec<String> {
    let Some(pactl) = &src.pactl else { return vec!["no pactl here".into()] };
    let run = |args: &[&str]| {
        let out = crate::proc::run_with_timeout(std::process::Command::new(pactl).args(args).env("LC_ALL", "C"), crate::proc::HELPER).ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    };
    let Some(sinks) = run(&["-f", "json", "list", "sinks"]) else { return vec!["pactl did not answer".into()] };
    let cards = run(&["-f", "json", "list", "cards"]).unwrap_or_default();
    let default = run(&["get-default-sink"]);
    let choices = crate::bt_latency::Choices::load(&src.data_dir);
    let lines = crate::bt_latency::report_lines(&sinks, &cards, default.as_deref().map(str::trim), &choices);
    if lines.is_empty() { vec!["no Bluetooth headphones or speaker connected".into()] } else { lines }
}

/// The H700 codec's sound state (`h700_volume::report_lines`): a report about noise at zero volume shows at once
/// whether the speaker route, its amplifier and a stream were on. Nothing where there is no `Codec` card.
fn codec_audio_lines(src: &Sources) -> Vec<String> {
    let amixer = src.sys("usr/bin/amixer");
    let run = |program: &str, args: &[&str]| -> Option<String> {
        let path = match program {
            "amixer" => amixer.exists().then(|| amixer.clone())?,
            "pactl" => src.pactl.clone()?,
            _ => return None,
        };
        let out = crate::proc::run_with_timeout(std::process::Command::new(path).args(args).env("LC_ALL", "C"), crate::proc::HELPER).ok()?;
        out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
    };
    crate::h700_volume::report_lines(&src.root, &src.storage, &run)
}

/// `display_version` of a libretro `.info` file.
fn info_version(info: &str) -> Option<String> {
    info.lines().find_map(|l| {
        let (k, v) = l.split_once('=')?;
        (k.trim() == "display_version").then(|| v.trim().trim_matches('"').to_string()).filter(|v| !v.is_empty())
    })
}

fn emulators_txt(src: &Sources) -> String {
    let mut s = String::from("[pocket_core]\n");
    for (core, systems) in crate::hostsys::routed_cores() {
        s.push_str(&format!("{core} = {}\n", systems.join(" ")));
    }
    s.push_str("\n[libretro_cores]\n");
    let mut seen = std::collections::HashSet::new();
    let mut cores = Vec::new();
    for (dir, origin) in src.core_dirs() {
        let Ok(rd) = std::fs::read_dir(&dir) else { continue };
        let mut names: Vec<String> = rd.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).filter(|n| n.ends_with("_libretro.so")).collect();
        names.sort();
        for name in names {
            if !seen.insert(name.clone()) {
                continue;
            }
            let info_name = name.replace(".so", ".info");
            let version = src.core_dirs().iter().find_map(|(d, _)| info_version(&std::fs::read_to_string(d.join(&info_name)).ok()?));
            let meta = std::fs::metadata(dir.join(&name)).ok();
            let date = meta.as_ref().and_then(|m| m.modified().ok()).and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| crate::crash::timestamp(d.as_secs()).chars().take(10).collect::<String>());
            cores.push(format!(
                "{} = {}, {origin}, {}, {}",
                name.trim_end_matches("_libretro.so"),
                version.map_or_else(|| "version not recorded".into(), |v| format!("version {v}")),
                date.unwrap_or_else(|| "date unknown".into()),
                meta.map_or_else(|| "size unknown".into(), |m| size_text(m.len()))
            ));
        }
    }
    if cores.is_empty() {
        cores.push("none found".into());
    }
    for c in cores {
        s.push_str(&c);
        s.push('\n');
    }
    // runemu.sh starts a standalone emulator through /usr/bin/start_<name>.sh; they come with ROCKNIX's version.
    s.push_str("\n[standalone_emulators]\n");
    let mut standalone: Vec<String> = std::fs::read_dir(src.sys("usr/bin"))
        .map(|rd| rd.flatten().filter_map(|e| Some(e.file_name().to_str()?.strip_prefix("start_")?.strip_suffix(".sh")?.to_string())).collect())
        .unwrap_or_default();
    standalone.sort();
    s.push_str(&if standalone.is_empty() { "none found".to_string() } else { format!("{} (part of the ROCKNIX version in system.txt)", standalone.join(" ")) });
    s.push('\n');
    s
}

// ---- secrets ------------------------------------------------------------------------------------------------------

/// What the Pocket itself knows is private, each with the marker it is replaced by: the Wi-Fi networks and their
/// passwords (ROCKNIX's `system.cfg`, NetworkManager's profiles), Bluetooth devices named after a person, the
/// RetroAchievements account, the host names (Tailscale's, the system's), the file sharing and SSH passwords.
pub fn known_secrets(src: &Sources) -> Vec<(String, &'static str)> {
    let mut out: Vec<(String, &'static str)> = Vec::new();
    let generic = system_words(src);
    let mut add = |v: &str, marker: &'static str| {
        let v = v.trim().trim_matches('"');
        if v.chars().count() >= 3 && !generic.contains(&v.to_lowercase()) {
            out.push((v.to_string(), marker));
        }
    };
    for line in std::fs::read_to_string(src.system_cfg()).unwrap_or_default().lines() {
        let Some((k, v)) = line.split_once('=') else { continue };
        let k = k.trim().to_ascii_lowercase();
        if k.contains("ssid") {
            add(v, "[wifi-name]");
        } else if ["key", "pass", "psk", "token", "secret"].iter().any(|w| k.contains(w)) {
            add(v, "[password]");
        } else if k.contains("user") || k.contains("login") {
            add(v, "[user]");
        } else if k.ends_with("hostname") {
            add(v, "[hostname]");
        }
    }
    if let Ok(rd) = std::fs::read_dir(src.nm_profiles()) {
        for e in rd.flatten() {
            // Only the network's name (`ssid=`) and its password: a profile's file name and `id=` are ROCKNIX's
            // ("wifi"), or the network's name again (wifictl names a profile after its SSID).
            for line in std::fs::read_to_string(e.path()).unwrap_or_default().lines() {
                match line.split_once('=') {
                    Some(("ssid", v)) => add(v, "[wifi-name]"),
                    Some(("psk" | "password" | "wep-key0", v)) => add(v, "[password]"),
                    _ => {}
                }
            }
        }
    }
    // Paired Bluetooth devices named after their owner ("Alex's AirPods"); a controller's model name stays, it tells
    // which pad a problem is about. ROCKNIX keeps BlueZ's pairings in /storage/.cache, BaseOS and the Brick in the
    // system's /var/lib/bluetooth (BaseOS: a link to its /data).
    let stores = [src.storage.join(".cache/bluetooth"), src.sys("var/lib/bluetooth")];
    for adapter in stores.iter().flat_map(|s| std::fs::read_dir(s).into_iter().flatten().flatten()) {
        for device in std::fs::read_dir(adapter.path()).into_iter().flatten().flatten() {
            for line in std::fs::read_to_string(device.path().join("info")).unwrap_or_default().lines() {
                if let Some(("Name" | "Alias", v)) = line.split_once('=') {
                    if ["'s", "\u{2019}s"].iter().any(|p| v.contains(&format!("{p} ")) || v.ends_with(p)) {
                        add(v, "[bluetooth-name]");
                    }
                }
            }
        }
    }
    if let Some(a) = crate::achievements::account::Account::load(&src.data_dir) {
        add(&a.username, "[user]");
        add(&a.display_name, "[user]");
        add(&a.token, "[token]");
    }
    if let Some(h) = crate::tailscale::Prefs::load(&src.data_dir).hostname {
        add(&h, "[hostname]");
    }
    if let Some(h) = read_trim(&src.sys("etc/hostname")) {
        add(&h, "[hostname]");
    }
    for p in ["share/password", "remote/password"] {
        if let Some(pw) = read_trim(&src.data_dir.join(p)) {
            add(&pw, "[password]");
        }
    }
    out
}

/// Words that are never a secret, whatever a setting holds: the names Linux, NetworkManager and ROCKNIX give
/// things, placeholders. Taking one out would take it out of every line ("wifi" from "[wifi-name]", "wlan0").
const GENERIC_WORDS: &[&str] = &[
    "rocknix", "localhost", "none", "true", "false", "auto", "default", "root", "admin", "user", "guest", "home", "wifi", "wi-fi", "wlan", "wlan0", "wlan1", "eth0", "ethernet", "wireless",
    "network", "hotspot", "bluetooth", "pocket", "retroid", "android",
];

/// [`GENERIC_WORDS`] and this system's own names, lower case: ROCKNIX's `OS_NAME`, `HW_DEVICE` and `DISTRO_DEVICE`
/// (its default host name is the chip, "SM8250", which is also in driver names such as "gcc-sm8250"), the chips of
/// the device tree's `compatible` ("qcom,sm8250") and its model ("Retroid Pocket Mini V2"). A host name the
/// player never changed says nothing about them.
fn system_words(src: &Sources) -> std::collections::HashSet<String> {
    let mut words: std::collections::HashSet<String> = GENERIC_WORDS.iter().map(|w| w.to_string()).collect();
    let os = std::fs::read_to_string(src.sys("etc/os-release")).unwrap_or_default();
    for key in ["OS_NAME", "NAME", "HW_DEVICE", "DISTRO_DEVICE", "HW_CPU"] {
        if let Some(v) = crate::update::os_release_field(&os, key) {
            words.insert(v.to_lowercase());
        }
    }
    let compatible = std::fs::read(src.sys("proc/device-tree/compatible")).unwrap_or_default();
    for c in String::from_utf8_lossy(&compatible).split('\0') {
        if let Some((_, chip)) = c.split_once(',') {
            words.insert(chip.trim().to_lowercase());
        }
    }
    if let Some(model) = read_trim(&src.sys("proc/device-tree/model")) {
        words.insert(model.to_lowercase());
    }
    words
}

// ---- the zip --------------------------------------------------------------------------------------------------

/// A zip of the entries (deflated, UTF-8 names, the time given as their date: local, as zip tools read it). No
/// ZIP64: a report is far below 4 GB.
pub fn zip(entries: &[(String, Vec<u8>)], local: &Stamp) -> Vec<u8> {
    let (time, date) = dos_time(local);
    let mut out = Vec::new();
    let mut central = Vec::new();
    for (name, data) in entries {
        let packed = miniz_oxide::deflate::compress_to_vec(data, 6);
        let (method, body): (u16, &[u8]) = if packed.len() < data.len() { (8, &packed) } else { (0, data) };
        let crc = crc32fast::hash(data);
        let offset = out.len() as u32;
        let head = |sig: u32, central: bool| {
            let mut h = Vec::new();
            h.extend(sig.to_le_bytes());
            if central {
                h.extend(0x031eu16.to_le_bytes()); // made by: Unix, 3.0
            }
            h.extend(20u16.to_le_bytes()); // needed: 2.0
            h.extend(0x0800u16.to_le_bytes()); // names in UTF-8
            h.extend(method.to_le_bytes());
            h.extend(time.to_le_bytes());
            h.extend(date.to_le_bytes());
            h.extend(crc.to_le_bytes());
            h.extend((body.len() as u32).to_le_bytes());
            h.extend((data.len() as u32).to_le_bytes());
            h.extend((name.len() as u16).to_le_bytes());
            h.extend(0u16.to_le_bytes()); // extra
            if central {
                h.extend(0u16.to_le_bytes()); // comment
                h.extend(0u16.to_le_bytes()); // disk
                h.extend(0u16.to_le_bytes()); // internal attributes
                h.extend((0o100644u32 << 16).to_le_bytes()); // a plain file, rw-r--r--
                h.extend(offset.to_le_bytes());
            }
            h.extend(name.as_bytes());
            h
        };
        out.extend(head(0x0403_4b50, false));
        out.extend(body);
        central.extend(head(0x0201_4b50, true));
    }
    let (cd_offset, cd_size, count) = (out.len() as u32, central.len() as u32, entries.len() as u16);
    out.extend(central);
    out.extend(0x0605_4b50u32.to_le_bytes());
    out.extend([0u8; 4]); // this disk, the directory's disk
    out.extend(count.to_le_bytes());
    out.extend(count.to_le_bytes());
    out.extend(cd_size.to_le_bytes());
    out.extend(cd_offset.to_le_bytes());
    out.extend(0u16.to_le_bytes());
    out
}

/// MS-DOS time and date of a local time (no earlier than 1980, the format's start).
fn dos_time(t: &Stamp) -> (u16, u16) {
    let (year, month, day) = if t.year < 1980 { (1980, 1, 1) } else { (t.year.min(2107) as u16, t.month as u16, t.day as u16) };
    (((t.hour as u16) << 11) | ((t.min as u16) << 5) | (t.sec as u16 / 2), ((year - 1980) << 9) | (month << 5) | day)
}

#[cfg(test)]
pub(crate) use tests::unzip;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    /// The entries of a zip of [`zip`], unpacked.
    pub(crate) fn unzip(z: &[u8]) -> Vec<(String, Vec<u8>)> {
        let le16 = |at: usize| u16::from_le_bytes([z[at], z[at + 1]]) as usize;
        let le32 = |at: usize| u32::from_le_bytes([z[at], z[at + 1], z[at + 2], z[at + 3]]) as usize;
        let eocd = (0..z.len() - 21).rev().find(|&i| z[i..].starts_with(b"PK\x05\x06")).expect("end record");
        let (count, mut at) = (le16(eocd + 10), le32(eocd + 16));
        let mut out = Vec::new();
        for _ in 0..count {
            assert!(z[at..].starts_with(b"PK\x01\x02"));
            let (method, crc, csize, size, name_len, local) = (le16(at + 10), le32(at + 16) as u32, le32(at + 20), le32(at + 24), le16(at + 28), le32(at + 42));
            let name = String::from_utf8(z[at + 46..at + 46 + name_len].to_vec()).unwrap();
            let data_at = local + 30 + le16(local + 26) + le16(local + 28);
            let raw = &z[data_at..data_at + csize];
            let data = if method == 8 { miniz_oxide::inflate::decompress_to_vec(raw).unwrap() } else { raw.to_vec() };
            assert_eq!(data.len(), size);
            assert_eq!(crc32fast::hash(&data), crc, "{name}");
            out.push((name, data));
            at += 46 + name_len;
        }
        out
    }

    fn games() -> Vec<GameName> {
        vec![
            GameName { system: "snes".into(), name: "Chrono Trigger".into(), path: "/storage/roms/snes/Chrono Trigger (USA).sfc".into() },
            GameName { system: "gba".into(), name: "Pokémon Emerald".into(), path: "/storage/roms/gba/Pokemon - Emerald Version (USA, Europe).gba".into() },
        ]
    }

    fn secrets() -> Vec<(String, &'static str)> {
        vec![
            ("Heimnetz Müller 5G".into(), "[wifi-name]"),
            ("hunter2-secret-psk".into(), "[password]"),
            ("RetroFan1987".into(), "[user]"),
            ("Zx81RaTokenAbCdEf0123".into(), "[token]"),
            ("alexs-pocket".into(), "[hostname]"),
            ("share-pass-77qq".into(), "[password]"),
        ]
    }

    /// ROCKNIX 20261001's `/etc/os-release`, as it is on the image.
    const ROCKNIX_OS_RELEASE: &str = include_str!("../testdata/report/rocknix-os-release");

    /// Made-up values that look like private ones, put together here from their parts: written out whole, the public
    /// export's leak check (scripts/public-tree.py) would take them for real ones, and keys, tokens and logins
    /// may never be allowed there. `{name}` in the fixtures stands for the value.
    fn fakes() -> [(&'static str, String); 9] {
        [
            ("{mac1}", ["a4", "c1", "38", "9f", "2e", "11"].join(":")),
            ("{mac2}", ["A4", "C1", "38", "9F", "2E", "12"].join("-")),
            ("{ts-ip}", ["100", "64", "12", "34"].join(".")),
            ("{ts-ip6}", ["fd7a", "115c", "a1e0", "", "1234", "5678"].join(":")),
            ("{tailnet-name}", ["pocket", "tail1234", "ts", "net"].join(".")),
            ("{ts-key}", ["tskey", "auth", "kAbC123CNTRL", "xyz"].join("-")),
            ("{ra-token}", ["Zx81RaToken", "AbCdEf0123"].concat()),
            ("{home}", ["", "home", "jdoe"].join("/")),
            ("{login-url}", ["https://jdoe:pa55word", "updates.example.org/update.json"].join("@")),
        ]
    }

    /// `text` with the [`fakes`] filled in.
    fn fill(text: &str) -> String {
        fakes().iter().fold(text.to_string(), |t, (k, v)| t.replace(k, v))
    }

    /// A log with one of each kind of private detail (testdata/report/private-log.txt, [`fill`]ed).
    fn fixture() -> String {
        fill(include_str!("../testdata/report/private-log.txt"))
    }

    /// Every private string of the fixture, none of which may be left.
    fn private() -> Vec<String> {
        let mut out: Vec<String> = [
            "Heimnetz", "hunter2", "RetroFan1987", "Zx81RaToken", "alexs-pocket", "share-pass-77qq", "Chrono Trigger", "Chrono", "Pokemon", "Pokémon", "Emerald", "Final Fantasy", "Secret of Mana",
            "192.0.2.10", "198.51.100.7", "2001:db8:85a3", "MFZWI3D-BONSGYC-YLTMRWG-C43ENR5-QXGZDMM-FZWI3DP-BONSGYY-LTMRWAD", "jdoe", "alex@example.org", "s3cr3t-cookie", "x9y8z7", "webtoken123",
            "482913", "pa55word", "MyCard",
        ]
        .iter()
        .map(|p| p.to_string())
        .collect();
        // The address and key fakes whole, the IPv6 one by its prefix.
        out.extend(fakes().into_iter().filter(|(k, _)| !matches!(*k, "{home}" | "{login-url}" | "{ts-ip6}")).map(|(_, v)| v));
        out.push(["fd7a", "115c", "a1e0"].join(":"));
        out
    }

    #[test]
    fn report_fixture_logs_leave_no_private_detail() {
        let r = Redactor::new(secrets(), &games());
        let fixture = fixture();
        assert!(!fakes().iter().any(|(k, _)| fixture.contains(k)), "every fake filled in");
        let clean = r.clean(&fixture);
        for p in &private() {
            assert!(!clean.to_lowercase().contains(&p.to_lowercase()), "{p:?} is still in:\n{clean}");
        }
        // What helps find the problem stays.
        for kept in ["10:00:00", "pocket_ui::web::server", "pocket-core 0.1.0", "6.8.0-rocknix", "127.0.0.1", "mgba_libretro.so", "fps=60", "exit code 1", ".sfc", ".gba", "temp=61C", "snes"] {
            assert!(clean.contains(kept), "{kept:?} went missing:\n{clean}");
        }
        for marker in ["[wifi-name]", "[password]", "[user]", "[token]", "[ip]", "[mac]", "[tailscale-key]", "[tailnet-name]", "[sync-device-id]", "[email]", "[removed]", "[game snes ", "[game gba ", "/home/[user]", "/var/media/[card]"] {
            assert!(clean.contains(marker), "no {marker:?} in:\n{clean}");
        }
    }

    #[test]
    fn report_game_names_become_the_same_code_as_their_files() {
        let r = Redactor::new(vec![], &games());
        let code = game_code("snes", "Chrono Trigger (USA)");
        let by_path = r.clean("start /storage/roms/snes/Chrono Trigger (USA).sfc now");
        assert_eq!(by_path, format!("start /storage/roms/snes/{code}.sfc now"));
        // The title alone (on the card, in a notice) gets the file's code.
        assert_eq!(r.clean("Chrono Trigger did not start"), format!("{code} did not start"));
        // Not in the library: the path's form still hides it, with the same kind of code.
        let unknown = r.clean("load roms/psx/Final Fantasy VII (Disc 1).chd: ok");
        assert_eq!(unknown, format!("load roms/psx/{}.chd: ok", game_code("psx", "Final Fantasy VII (Disc 1)")));
        // A name inside a word is no name: "Chrono" alone is a different game, "Emeraldine" a different word.
        assert_eq!(r.clean("Chronograph"), "Chronograph");
    }

    #[test]
    fn report_patterns_leave_ordinary_lines_alone() {
        let r = Redactor::new(vec![], &[]);
        for line in [
            "[  12.345] pocket-ui: frame 16.6 ms at 10:00:00",
            "core: mgba 0.10.3 (6.8.0) on 127.0.0.1",
            "error: pocket_ui::web::server: can't bind",
            "launcher: exit code 77, EmulationStation takes over",
            "key_mgmt=wpa-psk",
            "hotkey=select",
            "settings: text_size=large theme=cards",
        ] {
            assert_eq!(r.clean(line), line);
        }
    }

    #[test]
    fn report_covers_addresses_in_every_form_and_hidden_values() {
        let d = tmp("mac-forms");
        let src = pocket(&d);
        // Made up from their parts, as `fakes()` does: percent-encoded (a redirect URL's `client_mac`), bare twelve
        // hex digits, and the value of a hidden field.
        let encoded = ["a4", "c1", "38", "9f", "2e", "13"].join("%3A");
        let bare = ["a4c138", "9f2e14"].concat();
        std::fs::write(
            src.data_dir.join("logs/portal-last.html"),
            format!("client_mac={encoded} card={bare}\n<input type=hidden name=sessionid value=abc123>\n"),
        )
        .unwrap();
        let files = entries(&src, &games(), NOW, &LOCAL);
        let text = String::from_utf8_lossy(&files.iter().find(|(f, _)| f == "logs/portal-last.html").unwrap().1).into_owned();
        assert!(text.contains("client_mac=[mac]") && text.contains("card=[mac]"), "{text}");
        assert!(!text.contains("abc123"), "{text}");
        assert!(text.contains("name=sessionid"), "the field's name stays: {text}");
    }

    #[test]
    fn rc03_report_keeps_unicode_sensor_logs_and_redacts_addresses() {
        let r = Redactor::new(vec![], &[]);
        // The three-byte MAC lookahead used to end inside ° / µ / a CJK character.
        for ch in ["°", "µ", "界", "🎮"] {
            for prefix in ["", " ", "a", "ab", "ab ", "ab  ", "12:", "aa%3Abb:"] {
                let line = format!("{prefix}{ch}C: 47 °C, took 12 µs; peer aa:bb:cc:dd:ee:ff");
                assert_eq!(r.clean(&line), line.replace("aa:bb:cc:dd:ee:ff", "[mac]"));
            }
        }
        assert_eq!(r.clean("peer aa%3Abb%3Acc%3Add%3Aee%3Aff µs"), "peer [mac] µs");
        assert_eq!(r.clean("password=\"a\\µ\" µs"), "password=\"[removed]\" µs");
    }

    /// Four numbers below 1.0 are no address and stay; any others go, whatever the text calls them. The kernel's serial driver line stays,
    /// a serial number goes.
    #[test]
    fn report_versions_and_drivers_stay_addresses_and_serials_go() {
        let r = Redactor::new(vec![], &[]);
        for line in [
            "easyrpg = version 0.8.1.1, ROCKNIX, 2026-10-01, 9 MB",
            r#"{"name": "easyrpg", "version": "0.8.1.1"}"#,
            "core_version=0.8.1.1",
            "launching EasyRPG-0.8.1.1 for rpg2k",
            "player 0.8.1.1-rc2 built 2026",
            "pocket-ui 1.0.2, pocket-core 1.1.0",
            "pocket_ui = 1.0.2",
            "pocket-ui 0.11.0.1",
            "pocket_core = pocket-core 0.11.0.1",
            "[    1.234] Serial: 8250/16550 driver, 4 ports, IRQ sharing disabled",
        ] {
            assert_eq!(r.clean(line), line);
        }
        for (line, want) in [
            ("wlan0: connected to 203.0.113.64", "wlan0: connected to [ip]"),
            ("default via 198.51.100.1 dev wlan0", "default via [ip] dev wlan0"),
            ("ping -c1 -203.0.113.2", "ping -c1 -[ip]"),
            ("sync: peer 203.0.113.5-wlan0", "sync: peer [ip]-wlan0"),
            ("serverversion 198.51.100.5", "serverversion [ip]"),
            ("pocket-ui-host 198.51.100.6", "pocket-ui-host [ip]"),
            ("peer pocket-ui 198.51.100.7 joined", "peer pocket-ui [ip] joined"),
            ("wlan0 00005e00537f up", "wlan0 [mac] up"),
            ("commit 00:00:5e:00:53:7f", "commit [mac]"),
            // Whatever touches the address, it goes: a letter, a dash, a port, a network's size, a dot.
            ("peer192.168.1.42", "peer[ip]"),
            ("100.101.102.103up", "[ip]up"),
            ("peer-192.168.1.42", "peer-[ip]"),
            ("peer-203.0.113.9 joined", "peer-[ip] joined"),
            ("peer_203.0.113.9_wlan0", "peer_[ip]_wlan0"),
            ("client=192.168.1.42:443", "client=[ip]:443"),
            ("route 203.0.113.0/24 dev wlan0", "route [ip]/24 dev wlan0"),
            ("eth0.192.168.1.42 eth0.203.0.113.9", "eth0.[ip] eth0.[ip]"),
            ("IP 203.0.113.9.443 > 198.51.100.7.22: S", "IP [ip].443 > [ip].22: S"),
            ("IP 192.168.1.42.443 > 100.101.102.103.22: S", "IP [ip].443 > [ip].22: S"),
            ("from ::ffff:192.168.1.42", "from ::ffff:[ip]"),
            ("192.168.1.42-rc1 192.168.1.42+git 192.168.1.42~pre", "[ip]-rc1 [ip]+git [ip]~pre"),
            // The word "version" makes no version of an address.
            ("version 192.168.1.42", "version [ip]"),
            ("host_version=100.101.102.103", "host_version=[ip]"),
            ("v192.168.1.42", "v[ip]"),
            ("version 203.0.113.9", "version [ip]"),
            ("version 8.8.8.8:53", "version [ip]:53"),
            ("version 8.8.8.8/32", "version [ip]/32"),
            ("v8.8.8.8up", "v[ip]up"),
            ("rev8.8.8.8", "rev[ip]"),
            // pocket-ui's own version and commit stay only in the line the report wrote, never for an address after the name.
            ("pocket_ui = 0.11.0.1 (commit 13a8fc1cd5b2)", "pocket_ui = 0.11.0.1 (commit [mac])"),
            ("pocket-ui 198.51.100.50", "pocket-ui [ip]"),
            ("pocket_ui = 198.51.100.50", "pocket_ui = [ip]"),
            ("pocket_core = pocket-core 203.0.113.7", "pocket_core = pocket-core [ip]"),
            ("pocket-ui 1.2.3.4", "pocket-ui [ip]"),
            ("log\npocket-ui 198.51.100.50\nend", "log\npocket-ui [ip]\nend"),
            ("commit 00005e00537f", "commit [mac]"),
            ("merged commit 00005e00537f today", "merged commit [mac] today"),
            ("peer (commit 00005e00537f)", "peer (commit [mac])"),
            ("pocket_ui = my box (commit 00005e00537f)", "pocket_ui = my box (commit [mac])"),
            ("pocket_ui = 0.11.0 (commit 00005e00537f) x", "pocket_ui = 0.11.0 (commit [mac]) x"),
            ("pocket_ui = 0.11.0.1 (commit 00005e00537f)x", "pocket_ui = 0.11.0.1 (commit [mac])x"),
            ("pocket_ui = version (commit 00005e00537f)", "pocket_ui = version (commit [mac])"),
            ("pocket_ui = 0.11 (commit 00005e00537f)", "pocket_ui = 0.11 (commit [mac])"),
            ("pocket_ui = 0.1.2.3.4 (commit 00005e00537f)", "pocket_ui = 0.[ip] (commit [mac])"),
            ("pocket_ui = 1.2.3 (commit 00005e00537f)", "pocket_ui = 1.2.3 (commit [mac])"),
            ("pocket_ui = 0.11.0- (commit 00005e00537f)", "pocket_ui = 0.11.0- (commit [mac])"),
            ("pocket_ui = 0.11.0-rc..1 (commit 00005e00537f)", "pocket_ui = 0.11.0-rc..1 (commit [mac])"),
            ("pocket_ui = 0.11.0-1 (commit 00005e00537f)", "pocket_ui = 0.11.0-1 (commit [mac])"),
            ("pocket_ui = 0.11.0 x (commit 00005e00537f)", "pocket_ui = 0.11.0 x (commit [mac])"),
            ("x pocket_ui = 0.11.0 (commit 00005e00537f)", "x pocket_ui = 0.11.0 (commit [mac])"),
            ("pocket-ui 198.51.100.50-rc1", "pocket-ui [ip]-rc1"),
            ("pocket_ui = 198.51.100.50-rc.1 (commit 00005e00537f)", "pocket_ui = [ip]-rc.1 (commit [mac])"),
            ("serial=R5CT1234ABC", "serial=[removed]"),
            ("Serial: R5CT1234ABC", "Serial: [removed]"),
        ] {
            assert_eq!(r.clean(line), want);
        }
    }

    /// A public address goes also where the text calls it a version, a library's number or the end of a longer row. Only the lines
    /// the report wrote itself keep such numbers.
    #[test]
    fn a_public_address_called_a_version_goes() {
        let r = Redactor::new(vec![], &[]);
        for (line, want) in [
            ("version 8.8.8.8", "version [ip]"),
            ("Version: 8.8.8.8", "Version: [ip]"),
            ("ver=1.1.1.1", "ver=[ip]"),
            ("v8.8.8.8", "v[ip]"),
            ("v 9.9.9.9 up", "v [ip] up"),
            (r#"{"version": "8.8.4.4"}"#, r#"{"version": "[ip]"}"#),
            ("peer_version=8.8.8.8", "peer_version=[ip]"),
            ("peer.so.8.8.8.8", "peer.so.[ip]"),
            ("0.203.0.113.9:443", "0.[ip]:443"),
            ("1 0.8.8.8.8", "1 0.[ip]"),
            ("mupen64plus v2.6.0.1 starts", "mupen64plus v[ip] starts"),
            ("baseos = 1.7.2.1", "baseos = [ip]"),
            ("pocket-ui version 1.1.0.1", "pocket-ui version [ip]"),
        ] {
            for out in [r.clean(line), r.clean_phone(line), r.clean_around(line, &["baseos = 1.7.2.2".into()])] {
                assert_eq!(out, want);
            }
        }
        let ours = ["pocket_ui = 1.1.0.1 (commit 13a8fc1cd5b2)".to_string(), "baseos = 1.7.2.1".to_string()];
        let text = format!("{}\n{}\n", ours[0], ours[1]);
        assert_eq!(r.clean_around(&format!("{text}version 8.8.8.8\n"), &ours), format!("{text}version [ip]\n"));
    }

    /// The build's own line in system.txt keeps its commit whatever the version is. The same words anywhere else (another log, a
    /// second time in system.txt) may hold an address.
    #[test]
    fn report_keeps_the_commit_only_in_system_txts_own_line() {
        let r = Redactor::new(vec![], &[]);
        let own = "pocket_ui = 1.0.0 (commit 13a8fc1cd5b2)";
        let foreign = "pocket_ui = 1.0.0 (commit 00005e00537f)";
        let gone = "pocket_ui = 1.0.0 (commit [mac])";
        assert_eq!(r.clean_around(&format!("made = now\n{own}\nlast_crash = {foreign}\n{foreign}\n{own}\n"), &[own.to_string()]),
            format!("made = now\n{own}\nlast_crash = {gone}\n{gone}\n{gone}\n"));
        assert_eq!(r.clean_around(own, &[own.to_string()]), own);
        assert_eq!(r.clean_around(&format!("x {own}\n{own}x"), &[own.to_string()]), format!("x {gone}\n{gone}x"));
        assert_eq!(r.clean(own), gone);

        // In the report itself: what stands for the commit is the player's network name here as well. It stays in system.txt's own
        // line and goes everywhere else, also where another log holds that very line.
        let d = tmp("ownline");
        let src = pocket(&d);
        let line = version_line();
        let commit = line.split_once("(commit ").unwrap().1.trim_end_matches(')').to_string();
        std::fs::write(d.join("storage/.config/system/configs/system.cfg"), format!("wifi.ssid={commit}\n")).unwrap();
        std::fs::write(d.join("data/logs/net.log"), format!("{line}\nConnected to {commit}\n")).unwrap();
        let files = entries(&src, &games(), NOW, &LOCAL);
        let text = |name: &str| String::from_utf8_lossy(&files.iter().find(|(n, _)| n == name).unwrap().1).into_owned();
        let system = text("system.txt");
        assert_eq!((system.lines().filter(|l| *l == line).count(), system.matches(&commit).count()), (1, 1), "{system}");
        let net = text("logs/net.log");
        assert!(net.contains("Connected to ") && !net.contains(&commit), "{net}");
    }

    /// A Pocket as ROCKNIX sets it up: the host name is the chip ("SM8250"), the Wi-Fi profile is called "wifi". Those
    /// are ROCKNIX's words, not the player's: they stay everywhere, and the README is left as pocket-ui wrote it (it
    /// said "[[wifi-name]-name]"). The network's real name and password still go.
    #[test]
    fn report_rocknix_own_names_are_no_secrets() {
        let d = tmp("stock");
        let src = pocket(&d);
        let put = |rel: &str, text: &str| {
            let p = d.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        put("root/etc/hostname", "SM8250\n");
        put("root/proc/device-tree/compatible", "retroid,rpminiv2\0qcom,sm8250\0");
        put("storage/.config/system/configs/system.cfg", "system.hostname=SM8250\nroot.password=rocknix\nglobal.retroachievements.username=\nwifi.ssid=Heimnetz Müller 5G\nwifi.key=hunter2-secret-psk\n");
        put("storage/.config/NetworkManager/system-connections/wifi.nmconnection", "[connection]\nid=wifi\ntype=wifi\ninterface-name=wlan0\n[wifi]\nmode=infrastructure\nssid=Heimnetz Müller 5G\n[wifi-security]\nkey-mgmt=wpa-psk\npsk=hunter2-secret-psk\n");
        put("data/tailscale.json", "{}");
        put(
            "data/logs/kernel.log",
            "[    0.10] Serial: 8250/16550 driver, 4 ports, IRQ sharing disabled\n[    0.20] gcc-sm8250 100000.clock-controller: Registered clocks\n[    0.30] Machine model: Retroid Pocket Mini V2\n[    9.00] wlan0: connected to wifi (Heimnetz Müller 5G) at 203.0.113.64\n",
        );
        put("data/logs/pocket-ui.log", "launcher: easyrpg-0.8.1.1 on SM8250\nwifi: profile wifi up, wlan0 203.0.113.64\n");
        put("root/usr/lib/libretro/easyrpg_libretro.so", "ELF");
        put("root/usr/lib/libretro/easyrpg_libretro.info", "display_version = \"0.8.1.1\"\n");

        let secrets = known_secrets(&src);
        let values: Vec<&str> = secrets.iter().map(|(v, _)| v.as_str()).collect();
        for generic in ["wifi", "SM8250", "rocknix", "wlan0"] {
            assert!(!values.iter().any(|v| v.eq_ignore_ascii_case(generic)), "{generic:?} taken for a secret: {secrets:?}");
        }
        assert!(values.contains(&"Heimnetz Müller 5G") && values.contains(&"hunter2-secret-psk"), "{secrets:?}");

        let files = entries(&src, &games(), NOW, &LOCAL);
        let text = |n: &str| String::from_utf8_lossy(&files.iter().find(|(f, _)| f == n).unwrap().1).into_owned();
        let readme = text("README.txt");
        assert!(readme.contains("  Wi-Fi network names and passwords                       [wifi-name] [password]\n"), "{readme}");
        assert!(!readme.contains("[[") && !readme.contains("]-name]"), "{readme}");
        let kernel = text("logs/kernel.log");
        for kept in ["Serial: 8250/16550 driver", "gcc-sm8250 100000.clock-controller", "Retroid Pocket Mini V2", "wlan0: connected to wifi ([wifi-name]) at [ip]"] {
            assert!(kernel.contains(kept), "{kept:?} not in:\n{kernel}");
        }
        let ui = text("logs/pocket-ui.log");
        assert!(ui.contains("launcher: easyrpg-0.8.1.1 on SM8250") && ui.contains("wifi: profile wifi up, wlan0 [ip]"), "{ui}");
        let system = text("system.txt");
        assert!(system.contains("HW_DEVICE=\"SM8250\"") && !system.contains("[hostname]"), "{system}");
        assert!(text("emulators.txt").contains("easyrpg = version 0.8.1.1, ROCKNIX"), "{}", text("emulators.txt"));
        let all: String = files.iter().map(|(_, b)| String::from_utf8_lossy(b).into_owned()).collect();
        for p in ["Heimnetz", "hunter2", "203.0.113.64"] {
            assert!(!all.contains(p), "{p:?} is still in the report");
        }
    }

    /// ROCKNIX's os-release says OS_NAME and OS_VERSION (testdata/report/rocknix-os-release, from the 20261001 image);
    /// other systems NAME and VERSION.
    #[test]
    fn report_reads_rocknix_os_release() {
        let d = tmp("osrel");
        let src = pocket(&d);
        let system = |os: &str| {
            std::fs::write(d.join("root/etc/os-release"), os).unwrap();
            system_txt(&src, NOW)
        };
        let details = system(ROCKNIX_OS_RELEASE);
        assert!(details.contains("rocknix = ROCKNIX 20261001\n"));
        let build = if crate::update::release_build() { "release" } else { "development" };
        assert!(details.contains(&format!("build = {build}\n")), "the report distinguishes a development version from a release: {details}");
        assert!(details.contains(&format!("commit {}", option_env!("POCKETUI_COMMIT").unwrap_or("not recorded, a build of its own"))));
        assert!(system("NAME=\"Debian GNU/Linux\"\nVERSION=\"12 (bookworm)\"\n").contains("rocknix = Debian GNU/Linux 12 (bookworm)\n"));
        assert!(system("OS_NAME=\"ROCKNIX\"\n").contains("rocknix = ROCKNIX, version unknown\n"));
        assert!(system("HW_DEVICE=\"SM8250\"\n").contains("rocknix = unknown (no name or version in /etc/os-release)\n"));
    }

    /// BaseOS's four numbers stay in the one line of system.txt the report writes them in. The same line in a log, a second time
    /// in system.txt, or with anything else in it is no such line.
    #[test]
    fn report_keeps_the_complete_baseos_build_number() {
        let d = tmp("baseos");
        let src = pocket(&d);
        assert!(!system_txt(&src, NOW).contains("baseos = "));
        std::fs::write(d.join("root/etc/baseos-release"), BASEOS_RELEASE).unwrap();
        // What another program wrote into the system's own file and into a log.
        std::fs::write(d.join("root/etc/os-release"), "OS_NAME=\"ROCKNIX\"\nbaseos = 1.7.2.1\nbaseos = 8.8.8.8\n").unwrap();
        std::fs::write(d.join("data/logs/net.log"), "baseos = 1.7.2.1\nbaseos = 8.8.8.8\n").unwrap();
        let files = entries(&src, &games(), NOW, &LOCAL);
        let text = |name: &str| String::from_utf8_lossy(&files.iter().find(|(n, _)| n == name).unwrap().1).into_owned();
        let system = text("system.txt");
        let of = |t: &str| t.lines().filter(|l| l.starts_with("baseos = ")).map(str::to_string).collect::<Vec<_>>();
        assert_eq!(of(&system), ["baseos = 1.7.2.1", "baseos = [ip]", "baseos = [ip]"], "{system}");
        assert_eq!(of(&text("logs/net.log")), ["baseos = [ip]", "baseos = [ip]"]);
        let r = Redactor::new(vec![], &[]);
        for (line, want) in [
            ("baseos = 8.8.8.8", "baseos = [ip]"),
            ("baseos = 192.168.1.42", "baseos = [ip]"),
            ("baseos = 100.101.102.103\n", "baseos = [ip]\n"),
            ("baseos 1.7.2.1", "baseos [ip]"),
            ("peer baseos = 1.7.2.1", "peer baseos = [ip]"),
            ("baseos = 1.7.2.1 up", "baseos = [ip] up"),
            ("baseos = 1.7.2.1:443", "baseos = [ip]:443"),
            ("baseos = 1.7.2.1up", "baseos = [ip]up"),
        ] {
            assert_eq!(r.clean(line), want);
            if line.trim_end() != "baseos = 1.7.2.1" {
                assert_eq!(r.clean_around(line, &["baseos = 1.7.2.1".into()]), want);
            }
        }
        // A file that names an address as BaseOS's version is not believed.
        std::fs::write(d.join("root/etc/baseos-release"), BASEOS_RELEASE.replace("1.7.2.1", "192.168.1.42")).unwrap();
        assert!(own_lines(&src).iter().all(|l| !l.starts_with("baseos = ")));
    }

    const BASEOS_RELEASE: &str = "BASEOS_PLATFORM=h700\nBASEOS_TARGET=rg40xxv\nBASEOS_VERSION=1.7.2.1\nBASEOS_BUILD=v1.7.2-pocket.1\n";

    /// From 1.0 on as before it: the versions of a release and of a test build stay in system.txt's own lines, once each. A log
    /// says nothing about who wrote a line: a release's three numbers are no address there, four are.
    #[test]
    fn report_keeps_its_own_version_from_1_0_on() {
        let d = tmp("own-1-0");
        let src = pocket(&d);
        std::fs::write(d.join("root/etc/baseos-release"), BASEOS_RELEASE).unwrap();
        let raw = system_txt(&src, NOW);
        let own = own_lines(&src);
        assert_eq!(own.len(), 3);
        let core = raw.lines().find(|l| l.starts_with("pocket_core = ")).unwrap();
        let (mut at, whole) = (0, raw.replace(core, &own[1]));
        for line in &own {
            at += whole[at..].find(&format!("\n{line}\n")).unwrap_or_else(|| panic!("{line} in this order: {whole}")) + 1;
        }
        let r = Redactor::new(vec![], &[]);
        for version in ["1.0.2", "1.1.0", "1.1.0.1", "2.0.0.12", "3.4.0.2", "1.2.0-beta.1", "1.1.0.1-rc.1"] {
            let ours = [format!("pocket_ui = {version} (commit 13a8fc1cd5b2)"), format!("pocket_core = pocket-core {version}"), "baseos = 1.7.2.1".to_string()];
            let text = format!("report_made = now\n{}\npeers = 192.168.1.42, 100.101.102.103\n", ours.join("\n"));
            assert_eq!(r.clean_around(&text, &ours), text.replace("192.168.1.42, 100.101.102.103", "[ip], [ip]"));
            // Said a second time, with something behind it or in another order, a line is like any other.
            let twice = r.clean_around(&format!("{text}{text}"), &ours);
            assert_eq!(twice.matches("13a8fc1cd5b2").count(), 1, "{twice}");
            assert_eq!(twice.matches("1.7.2.1").count(), 1, "{twice}");
        }
        // This build's own numbers are no licence for a port, a foreign address or a foreign commit after its name.
        let ours = ["pocket_ui = 1.1.0.1 (commit 13a8fc1cd5b2)".to_string(), "pocket_core = pocket-core 1.1.0.1".to_string()];
        for (line, want) in [
            ("pocket-ui 1.1.0.1:443", "pocket-ui [ip]:443"),
            ("pocket-ui 1.1.0.1", "pocket-ui [ip]"),
            ("pocket-ui 1.1.0 started", "pocket-ui 1.1.0 started"),
            ("pocket_core = pocket-core 1.1.0.1:443", "pocket_core = pocket-core [ip]:443"),
            ("pocket_core = pocket-core 1.1.0.1up", "pocket_core = pocket-core [ip]up"),
            ("pocket_ui = 1.1.0.1 (commit 00005e00537f)", "pocket_ui = [ip] (commit [mac])"),
            ("pocket_ui = 1.1.0 (commit 00005e00537f)", "pocket_ui = 1.1.0 (commit [mac])"),
        ] {
            assert_eq!(r.clean_around(line, &ours), want);
            assert_eq!(r.clean(line), want);
        }
    }

    #[test]
    fn report_zip_reads_back_with_every_file() {
        let entries = vec![("README.txt".to_string(), b"hello\n".to_vec()), ("logs/pocket-ui.log".to_string(), "line\n".repeat(5000).into_bytes())];
        let z = zip(&entries, &LOCAL);
        assert!(z.len() < 2000, "the repeated log is deflated: {}", z.len());
        assert_eq!(unzip(&z), entries);
    }

    /// 2026-10-26 14:05:07 UTC ...
    const NOW: u64 = 1_793_023_507;
    /// ... is 15:05:07 on a Pocket in Vienna.
    const LOCAL: Stamp = Stamp { year: 2026, month: 10, day: 26, hour: 15, min: 5, sec: 7 };

    #[test]
    fn report_file_name_has_date_and_time() {
        assert_eq!(file_name(&LOCAL), "report-2026-10-26-150507.zip");
        assert_eq!(dos_time(&LOCAL), ((15 << 11) | (5 << 5) | 3, (46 << 9) | (10 << 5) | 26));
        assert_eq!(dos_time(&Stamp { year: 1970, month: 1, day: 1, hour: 0, min: 0, sec: 0 }).1, (1 << 5) | 1, "a clock never set: 1980");
    }

    /// "Download on phone" offers the bytes kept from the write: exactly the file saved on the card, which stays where
    /// it always was.
    #[test]
    fn the_kept_bytes_are_exactly_the_saved_zip() {
        let d = tmp("kept");
        let src = pocket(&d);
        let (saved, kept) = write_kept(&src, &games(), NOW, &LOCAL).unwrap();
        assert_eq!(std::fs::read(&saved.path).unwrap(), kept);
        assert_eq!(saved.bytes, kept.len() as u64);
        assert!(saved.path.starts_with(&src.out_dir));
    }

    /// The device check: a report made at 16:39 was called "…-153939.zip" (UTC). The name, the README and the zip's
    /// file times are the Pocket's clock, as the screenshots'; system.txt and the README keep UTC for the logs.
    #[test]
    fn report_file_name_is_the_pockets_clock_not_utc() {
        let d = tmp("local");
        let src = pocket(&d);
        let saved = write(&src, &games(), NOW, &LOCAL).unwrap();
        assert_eq!(saved.name, "report-2026-10-26-150507.zip", "not 140507 (UTC)");
        let z = std::fs::read(&saved.path).unwrap();
        assert_eq!(u16::from_le_bytes([z[10], z[11]]) >> 11, 15, "the zip's file time is local too");
        let files = unzip(&z);
        let readme = String::from_utf8_lossy(&files[0].1).into_owned();
        assert!(readme.contains("Made on 2026-10-26 15:05:07 on the Pocket's clock (2026-10-26 14:05:07 UTC, the time in the logs)"), "{readme}");
        let system = String::from_utf8_lossy(&files.iter().find(|(n, _)| n == "system.txt").unwrap().1).into_owned();
        assert!(system.contains("report_made = 2026-10-26 14:05:07 UTC"), "{system}");
    }

    fn tmp(name: &str) -> crate::testutil::TestDir {
        TestDir::new(&format!("report-{name}"))
    }

    /// A made-up Pocket: data folder, logs, system files, accounts.
    fn pocket(d: &Path) -> Sources {
        let put = |rel: &str, text: &str| {
            let p = d.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        put("data/settings.json", &r#"{"onboarded": true, "theme": "cabinet", "update_url": "{login}198.51.100.7/update.json"}"#.replace("{login}", "https://jdoe:pa55word@"));
        put("data/sleep.json", r#"{"screen_off": 120}"#);
        put("data/fallback.json", r#"["/storage/roms/snes/Chrono Trigger (USA).sfc"]"#);
        put("data/recents.json", r#"[{"name": "Chrono Trigger"}]"#);
        put("data/retroachievements.json", &fill(r#"{"username": "RetroFan1987", "token": "{ra-token}"}"#));
        put("data/tailscale.json", r#"{"hostname": "alexs-pocket"}"#);
        put("data/share/password", "share-pass-77qq\n");
        put("data/crash.log", "2026-10-26 10:00:00 UTC pocket-ui panicked at src/main.rs:1:1: Chrono Trigger crashed\n");
        put("data/logs/pocket-ui.log", &fixture());
        put("data/logs/kernel.log", &fill("[ 1.0] wlan0: associated with {mac1} (SyncDevice42, key x9y8z7-long)\n[ 2.0] bluetooth: Alex's AirPods Pro connected, Xbox Wireless Controller connected\n"));
        put("data/logs/net.log", &fill("[ 3.0] host iwd[2]: Connected to Heimnetz Müller 5G ({mac1})\n[ 3.1]   Heimnetz Müller 5G:1111:802-11-wireless\n"));
        put("storage/.cache/bluetooth/AA:BB:CC:DD:EE:FF/11:22:33:44:55:66/info", "[General]\nName=Alex's AirPods Pro\n");
        put("storage/.cache/bluetooth/AA:BB:CC:DD:EE:FF/11:11:11:11:11:11/info", "[General]\nName=Xbox Wireless Controller\n");
        put("data/logs/boot-3-2026-10-25-090000/pocket-ui.log", "previous: roms/gba/Pokemon - Emerald Version (USA, Europe).gba\n");
        put(
            "data/logs/portal-last.html",
            &fill(r#"<h1>Internet Access - please wait.</h1><img src="/logo?mac={mac1}&ip={ts-ip}"><form action="http://192.0.2.10/guest"><input type=hidden name=mac value="{mac1}"></form>"#),
        );
        put("data/logs/boot-3-2026-10-25-090000/portal-last.html", &fill("the sign-in page before, with {mac2} in it"));
        put("data/store/installed.json", r#"{"packages": {"mgba": {"version": "0.10.3"}}}"#);
        put("storage/.config/system/configs/system.cfg", "wifi.enabled=1\nwifi.ssid=Heimnetz Müller 5G\nwifi.key=hunter2-secret-psk\n");
        put("storage/.config/NetworkManager/system-connections/SyncDevice42.nmconnection", "[wifi]\nssid=SyncDevice42\n[wifi-security]\npsk=x9y8z7-long\n");
        put("storage/cores/mgba_libretro.so", "ELF");
        put("root/usr/lib/libretro/snes9x_libretro.so", "ELF");
        put("root/usr/lib/libretro/snes9x_libretro.info", "display_name = \"Nintendo - SNES (Snes9x)\"\ndisplay_version = \"1.62.3\"\n");
        put("root/usr/bin/start_ppsspp.sh", "#!/bin/sh\n");
        put("root/etc/os-release", ROCKNIX_OS_RELEASE);
        put("root/etc/hostname", "alexs-pocket\n");
        put("root/proc/device-tree/model", "Retroid Pocket Mini V2\0");
        put("root/proc/uptime", "7980.12 1000.0\n");
        put("root/proc/meminfo", "MemTotal: 3800000 kB\nMemAvailable: 2000000 kB\n");
        put("root/proc/mounts", "/dev/mmcblk1p2 /storage ext4 rw 0 0\n/dev/sda1 /var/media/MyCard vfat rw 0 0\n");
        std::fs::create_dir_all(d.join("root/storage")).unwrap();
        std::fs::create_dir_all(d.join("root/var/media/MyCard")).unwrap();
        Sources {
            data_dir: d.join("data"),
            live_log: d.join("nowhere.log"),
            root: d.join("root"),
            storage: d.join("storage"),
            battery: d.join("battery"),
            pocket_core: d.join("no-pocket-core"),
            out_dir: d.join("roms/pocket-ui/reports"),
            card_dir: None,
            pactl: None,
            card_logs: None,
        }
    }

    #[test]
    fn report_bundle_has_its_files_and_nothing_private() {
        let d = tmp("bundle");
        let mut src = pocket(&d);
        // Headphones on LDAC: system.txt names the codec, never their address or name.
        let fixtures = crate::testutil::manifest_dir().join("src/fixtures");
        let pactl = d.join("pactl");
        crate::testutil::write_executable(&pactl, format!(
            "#!/bin/sh\ncase \"$*\" in\n  \"-f json list sinks\") cat {f}/pactl-sinks-bluetooth.json ;;\n  \"-f json list cards\") cat {f}/pactl-cards-bluetooth.json ;;\n  get-default-sink) echo bluez_output.AC_80_0A_12_34_56.1 ;;\n  *) exit 1 ;;\nesac\n",
            f = fixtures.display()
        ));
        src.pactl = Some(pactl);
        let saved = write(&src, &games(), NOW, &LOCAL).unwrap();
        assert_eq!(saved.name, "report-2026-10-26-150507.zip");
        assert_eq!(saved.path, src.out_dir.join(&saved.name));
        let files = unzip(&std::fs::read(&saved.path).unwrap());
        let names: Vec<&str> = files.iter().map(|(n, _)| n.as_str()).collect();
        for want in ["README.txt", "system.txt", "emulators.txt", "settings/settings.json", "settings/sleep.json", "settings/fallback.json", "settings/store-installed.json", "logs/pocket-ui.log", "logs/kernel.log", "logs/net.log", "logs/crash.log", "logs/previous-boot/pocket-ui.log", "logs/portal-last.html", "logs/previous-boot/portal-last.html"] {
            assert!(names.contains(&want), "{want} missing from {names:?}");
        }
        for never in ["settings/recents.json", "settings/retroachievements.json", "settings/tailscale.json"] {
            assert!(!names.contains(&never), "{never} must not be in the report");
        }
        let all: String = files.iter().map(|(n, d)| format!("== {n}\n{}\n", String::from_utf8_lossy(d))).collect();
        for p in private().iter().map(String::as_str).chain(["SyncDevice42", "x9y8z7-long", "AirPods Pro", "AC:80:0A", "AC_80_0A", "WH-1000XM4"]) {
            assert!(!all.to_lowercase().contains(&p.to_lowercase()), "{p:?} is still in the report:\n{all}");
        }
        let text = |n: &str| String::from_utf8_lossy(&files.iter().find(|(f, _)| f == n).unwrap().1).into_owned();
        let system = text("system.txt");
        for want in ["rocknix = ROCKNIX 20261001", "device = Retroid Pocket Mini V2", "uptime = 2 h 13 min", "pocket_core = not found", "/storage = ", "removable card or stick 1 = ", "last_crash = 2026-10-26", "[bluetooth_audio]\nsink_1 = default\nsink_1_codec = ldac\nsink_1_profile = a2dp-sink", "sink_1_low_latency = on"] {
            assert!(system.contains(want), "{want:?} not in system.txt:\n{system}");
        }
        let emus = text("emulators.txt");
        for want in ["mgba = version not recorded, from the Store", "snes9x = version 1.62.3, ROCKNIX", "ppsspp", "gba"] {
            assert!(emus.contains(want), "{want:?} not in emulators.txt:\n{emus}");
        }
        assert!(text("logs/kernel.log").contains("[bluetooth-name] connected, Xbox Wireless Controller connected"), "{}", text("logs/kernel.log"));
        let net = text("logs/net.log");
        assert!(net.contains("Connected to ") && !net.contains("Heimnetz") && !net.contains("{mac1}"), "{net}");
        assert!(text("logs/portal-last.html").contains("please wait"), "{}", text("logs/portal-last.html"));
        let readme = text("README.txt");
        assert!(readme.contains("logs/pocket-ui.log") && readme.contains("GitHub"), "{readme}");
        assert!(readme.contains(&format!("write to {}.", crate::CONTACT)) && !readme.contains("{contact}"), "{readme}");
        assert!(readme.contains("logs/portal-last.html") && readme.contains("needed a full browser"), "{readme}");
        assert!(!std::fs::read_dir(&src.out_dir).unwrap().flatten().any(|e| e.file_name().to_string_lossy().ends_with(".part")));
    }

    /// An RG40XX V on BaseOS, 20.12.2026: Bluetooth stopped at "turning on", and the tester's report had neither the
    /// card's boot.log nor its bluetooth.log. A card with a start script (POCKETUI_BRICK_CARD) puts both in, their `.old`
    /// half too, cleaned like every other log; a card without them says they are missing.
    #[test]
    fn a_card_started_pocket_ui_reports_the_cards_boot_and_bluetooth_logs() {
        let d = tmp("card-logs");
        let mut src = pocket(&d);
        assert_eq!(card_logs_dir(Some("/mnt/sdcard/pocket-ui".into())), Some(PathBuf::from("/mnt/sdcard/pocket-ui/logs")));
        assert_eq!(card_logs_dir(Some("".into())), None);
        assert_eq!(card_logs_dir(None), None);
        let card = d.join("card/pocket-ui/logs");
        std::fs::create_dir_all(&card).unwrap();
        std::fs::write(card.join("boot.log.old"), "[+3.1s] === BaseOS boot: target=rg40xxv device=rg40xx-v (the start before) ===\n").unwrap();
        std::fs::write(card.join("boot.log"), fill("[+3.4s] audio: route audiocodec\n[+9.0s] wifi: wlan0 up as {mac1} on Heimnetz Müller 5G\nbrick-bluetooth: Bluetooth did not start: the adapter did not power on (details in logs/bluetooth.log)\n")).unwrap();
        std::fs::write(card.join("bluetooth.log"), fill("[+40.1s] === start on rg40xx-v (BaseOS 1.6.0) ===\n[+46.2s] chip attached (hci0) after 1 s more\n[+47.0s] FAILED: the adapter did not power on\n  | Failed to set power on: org.bluez.Error.Blocked\n  | Device {mac2} Alex's AirPods Pro\n")).unwrap();
        // BaseOS keeps the pairings in the system's /var/lib/bluetooth: an owner's name from there goes too.
        let store = d.join("root/var/lib/bluetooth/00:00:5E:00:53:01/00:00:5E:00:53:42");
        std::fs::create_dir_all(&store).unwrap();
        std::fs::write(store.join("info"), "[General]\nName=Robin's Buds Live\n").unwrap();
        std::fs::OpenOptions::new().append(true).open(card.join("bluetooth.log")).unwrap()
            .write_all(b"  | [NEW] Device 00:00:5E:00:53:42 Robin's Buds Live\n").unwrap();
        src.card_logs = card_logs_dir(Some(d.join("card/pocket-ui").into_os_string()));
        let files = entries(&src, &games(), NOW, &LOCAL);
        let text = |n: &str| files.iter().find(|(f, _)| f == n).map(|(_, b)| String::from_utf8_lossy(b).into_owned());
        let boot = text("logs/boot.log").expect("the card's boot.log is in the report");
        assert!(boot.contains("(the start before)") && boot.contains("route audiocodec") && boot.contains("Bluetooth did not start"), "{boot}");
        let bt = text("logs/bluetooth.log").expect("the card's bluetooth.log is in the report");
        assert!(bt.contains("FAILED: the adapter did not power on") && bt.contains("org.bluez.Error.Blocked"), "{bt}");
        let both = format!("{boot}{bt}");
        for p in private().iter().map(String::as_str).chain(["Heimnetz", "AirPods Pro", "Robin's Buds", "00:00:5E:00:53:42"]) {
            assert!(!both.to_lowercase().contains(&p.to_lowercase()), "{p:?} is still in the card logs:\n{both}");
        }
        let readme = text("README.txt").unwrap();
        assert!(readme.contains("logs/boot.log") && readme.contains("logs/bluetooth.log") && readme.contains("every step of Bluetooth"), "{readme}");
        // A card whose start never wrote them: named as missing, nothing made up.
        std::fs::remove_file(card.join("bluetooth.log")).unwrap();
        let files = entries(&src, &games(), NOW, &LOCAL);
        assert!(!files.iter().any(|(n, _)| n == "logs/bluetooth.log"));
        let readme = String::from_utf8_lossy(&files[0].1).into_owned();
        assert!(readme.contains("  bluetooth.log"), "{readme}");
        // Not a card start (ROCKNIX, Android, a desktop): no card logs asked for.
        src.card_logs = None;
        let files = entries(&src, &games(), NOW, &LOCAL);
        assert!(!files.iter().any(|(n, _)| n == "logs/boot.log" || n == "logs/bluetooth.log"));
        assert!(!String::from_utf8_lossy(&files[0].1).contains("bluetooth.log"));
    }

    /// R36S, 22.11.2026: with an ArkOS card read in place in TF2, `/storage/roms` is the internal storage (ext4 on the system
    /// card), so the saved report was where a computer can't read it. With a games card in the second slot a copy goes
    /// into its `reports` folder and the sheet names that place; a card that can't take it leaves the report as it was.
    #[test]
    fn a_report_also_goes_onto_the_games_card_in_the_second_slot() {
        let d = tmp("games-card");
        let mut src = pocket(&d);
        src.card_dir = Some(d.join("card/pocket-ui/reports"));
        let saved = write(&src, &games(), NOW, &LOCAL).unwrap();
        let copy = d.join("card/pocket-ui/reports").join(&saved.name);
        assert!(saved.on_card, "no copy on the card");
        assert_eq!(std::fs::read(&copy).unwrap(), std::fs::read(&saved.path).unwrap());
        assert_eq!(saved.where_text(), WHERE_CARD);
        assert!(WHERE_CARD.contains("second slot") && WHERE_CARD.contains("computer"), "{WHERE_CARD}");
        assert!(!std::fs::read_dir(d.join("card/pocket-ui/reports")).unwrap().flatten().any(|e| e.file_name().to_string_lossy().ends_with(".part")));

        // A card that can't take it (a file where its folder should be): the report is saved, the sheet says roms/pocket-ui/reports.
        let e = tmp("games-card-blocked");
        let mut src = pocket(&e);
        std::fs::create_dir_all(e.join("card/pocket-ui")).unwrap();
        std::fs::write(e.join("card/pocket-ui/reports"), "in the way").unwrap();
        src.card_dir = Some(e.join("card/pocket-ui/reports"));
        let saved = write(&src, &games(), NOW, &LOCAL).unwrap();
        assert!(!saved.on_card && saved.path.exists());
        assert_eq!(saved.where_text(), WHERE);

        // No second card: as before.
        let f = tmp("games-card-none");
        let saved = write(&pocket(&f), &games(), NOW, &LOCAL).unwrap();
        assert!(!saved.on_card);
        assert_eq!(saved.where_text(), WHERE);
    }

    #[test]
    fn r36s_test7_a_one_card_rocknix_report_is_available_on_flash() {
        let d = tmp("one-card");
        let mut src = pocket(&d);
        src.out_dir = src.storage.join("roms/pocket-ui/reports");
        let mounts = src.root.join("proc/mounts");
        let one_card = "/dev/mmcblk0p1 /flash vfat rw 0 0\n/dev/mmcblk0p2 /storage ext4 rw 0 0\n";
        std::fs::write(&mounts, one_card).unwrap();
        let flash = src.root.join("flash/reports");
        let saved = write(&src, &games(), NOW, &LOCAL).unwrap();
        let copy = flash.join(&saved.name);
        assert!(copy.is_file(), "the copy must be on the PC-readable boot partition");
        assert_eq!(std::fs::read(copy).unwrap(), std::fs::read(&saved.path).unwrap());
        assert!(saved.where_text().contains("ROCKNIX"), "{}", saved.where_text());
        assert_eq!(std::fs::read_dir(flash).unwrap().count(), 1, "no partial file remains");

        let elsewhere = src.root.join("elsewhere/reports");
        src.card_dir = Some(elsewhere.clone());
        std::fs::write(&mounts, format!("{one_card}/dev/mmcblk1p1 /storage/games-external exfat rw 0 0\n")).unwrap();
        let next = Stamp { sec: LOCAL.sec + 1, ..LOCAL };
        let saved = write(&src, &games(), NOW, &next).unwrap();
        assert_eq!(saved.where_text(), WHERE_CARD);
        assert!(elsewhere.join(&saved.name).is_file());
        assert!(!src.root.join("flash/reports").join(&saved.name).exists());
    }

    /// Which second card counts: one mounted on the games card's place, on another file system than the reports folder
    /// (with ROCKNIX's own automount the games share is already the card, nothing is copied).
    #[test]
    fn the_games_card_counts_only_when_mounted_apart_from_the_reports_folder() {
        let d = tmp("games-card-mounts");
        let out = d.join("roms/pocket-ui/reports");
        let card = d.join("card");
        std::fs::create_dir_all(&card).unwrap();
        let line = |mp: &Path| format!("/dev/mmcblk1p1 {} exfat rw 0 0\n", mp.display());
        assert_eq!(games_card_reports("", &card, &out), None, "not mounted");
        assert_eq!(games_card_reports(&line(&card), &card, &out), None, "the same file system as the reports folder");
        // /proc is its own file system everywhere: a card mounted apart.
        let proc_card = Path::new("/proc");
        assert_eq!(games_card_reports(&line(proc_card), proc_card, &out), Some(proc_card.join(SHARE_FOLDER)));
        assert_eq!(games_card_reports(&line(proc_card), &card, &out), None, "another mount point");
        // Missing or empty: a card listed but gone (taken out), an empty or unreadable /proc/mounts.
        let gone = d.join("taken-out");
        assert_eq!(games_card_reports(&line(&gone), &gone, &out), None, "a card that isn't there");
        assert_eq!(games_card_reports("\n\n garbage", &card, &out), None);
        assert!(games_card_reports(&line(proc_card), proc_card, &d.join("nowhere/at/all")).is_some(), "a reports folder not made yet");
        assert_eq!(GAMES_CARD, "/storage/games-external", "where games-card.sh and ROCKNIX's automount put TF2");
    }

    #[test]
    fn report_carries_the_shutdown_log_of_this_boot_and_the_one_before_cleaned() {
        let d = tmp("shutdown-log");
        let src = pocket(&d);
        let logs = src.data_dir.join("logs");
        std::fs::write(
            logs.join("boot-3-2026-10-25-090000/shutdown.log"),
            "[ 100.000] 2026-10-25 21:00:00 UTC PowerOff: RTC alarm disarm verified (before=1793051031 write=ok after=none alarm_IRQ=no alrm_pending=no tries=1)\n[ 100.500] 2026-10-25 21:00:01 UTC PowerOff: `systemctl poweroff` ended: exit 0 from 192.0.2.164\n",
        )
        .unwrap();
        std::fs::write(logs.join("shutdown.log"), "[ 50.000] 2026-10-26 15:00:00 UTC Reboot asked (Asked)\n").unwrap();
        // The start before that one: the Power off that came back on happened there.
        std::fs::create_dir_all(logs.join("boot-2-2026-10-24-090000")).unwrap();
        std::fs::write(logs.join("boot-2-2026-10-24-090000/shutdown.log"), "[ 20.000] 2026-10-24 21:00:00 UTC PowerOff asked (Asked)\n").unwrap();
        std::fs::write(logs.join("boot-2-2026-10-24-090000/pocket-ui.log"), "second last boot\n").unwrap();
        let files = entries(&src, &games(), NOW, &LOCAL);
        let text = |n: &str| files.iter().find(|(f, _)| f == n).map(|(_, d)| String::from_utf8_lossy(d).into_owned());
        let previous = text("logs/previous-boot/shutdown.log").expect("the previous boot's shutdown log");
        assert!(previous.contains("ended: exit 0") && previous.contains("before=1793051031"), "{previous}");
        assert!(!previous.contains("192.0.2.164"), "cleaned like the other logs: {previous}");
        assert!(text("logs/shutdown.log").unwrap().contains("Reboot asked"));
        assert!(text("logs/boot-before-that/shutdown.log").unwrap().contains("PowerOff asked"));
        assert!(text("logs/boot-before-that/pocket-ui.log").unwrap().contains("second last boot"));
        let readme = text("README.txt").unwrap();
        assert!(readme.contains("logs/shutdown.log") && readme.contains("logs/previous-boot/shutdown.log"), "{readme}");
        // A boot with no power off has none, and that is no missing file to explain.
        std::fs::remove_file(logs.join("shutdown.log")).unwrap();
        let files = entries(&src, &games(), NOW, &LOCAL);
        assert!(!files.iter().any(|(n, _)| n == "logs/shutdown.log"));
        assert!(!String::from_utf8_lossy(&files[0].1).contains("shutdown.log (no"), "no 'missing' line for it");
    }

    /// RG40XX V, static and ticks at 0 %: a problem report had no word on the codec. system.txt now says
    /// whether the worker ran, the PCM was open, which switches were on, the amplifier's enable line, the sink and the
    /// streams, read from the device's own amixer capture; a Bluetooth sink is named only by its kind.
    #[test]
    fn report_shows_the_h700_codec_state_for_noise_at_zero() {
        let d = tmp("codec");
        let mut src = pocket(&d);
        let put = |rel: &str, text: &str| {
            let p = d.join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        put("root/proc/asound/Codec/pcm0p/sub0/status", "state: RUNNING\nowner_pid   : 812\n");
        put("root/sys/kernel/debug/gpio", "gpiochip1: GPIOs 256-287, parent: platform/7022000.pinctrl, 7022000.pinctrl:\n gpio-259 (                    |hp-det              ) in  lo IRQ\n gpio-261 (                    |allwinner,pa        ) out hi\n");
        put("storage/.config/wireplumber/wireplumber.conf.d/51-no-suspend.conf", "x");
        put("storage/.config/wireplumber/wireplumber.conf.d/alice-home-Ys.conf", "x");
        put("storage/.config/pipewire/pipewire.conf.d/10-rg556-quantum.conf", "x");
        let capture = crate::testutil::manifest_dir().join("testdata/audio/h616-muted-amixer.txt");
        let sinks = d.join("sinks.json");
        std::fs::write(&sinks, r#"[{"name":"alsa_output._sys_devices_platform_soc_5096000.codec_sound_card0.HiFi__Speaker__sink","state":"RUNNING","mute":false,"volume":{"front-left":{"value_percent":"0%"},"front-right":{"value_percent":"0%"}}},{"name":"bluez_output.AC_80_0A_12_34_56.1","state":"SUSPENDED","mute":false,"volume":{"front-left":{"value_percent":"40%"}}}]"#).unwrap();
        let inputs = d.join("inputs.json");
        std::fs::write(&inputs, r#"[{"index":7,"properties":{"application.name":"pocket-ui","application.process.binary":"pocket-ui"}},{"index":8,"properties":{"application.name":"Ys","media.name":"Ys"}},{"index":9,"properties":{"application.process.binary":"alice-laptop"}},{"index":10,"properties":{"application.process.binary":"retroarch","application.name":"Ys"}}]"#).unwrap();
        crate::testutil::write_executable(&d.join("root/usr/bin/amixer"), format!("#!/bin/sh\n[ \"$*\" = \"-c Codec contents\" ] && cat {}\n", capture.display()));
        let pactl = d.join("pactl");
        src.pactl = Some(pactl.clone());
        let system = |sink: &str| {
            crate::testutil::write_executable(&pactl, format!(
                "#!/bin/sh\ncase \"$*\" in\n  \"-f json list sinks\") cat {} ;;\n  \"-f json list sink-inputs\") cat {} ;;\n  get-default-sink) echo {sink} ;;\n  *) exit 1 ;;\nesac\n",
                sinks.display(), inputs.display()
            ));
            system_txt(&src, NOW)
        };
        let text = system("alsa_output._sys_devices_platform_soc_5096000.codec_sound_card0.HiFi__Speaker__sink");
        let section = text.split("[codec_audio]\n").nth(1).unwrap_or_else(|| panic!("no codec section:\n{text}"));
        let section = section.split("\n\n").next().unwrap();
        for want in [
            "keeper = ",
            "pcm = open, RUNNING",
            "Speaker Switch = off",
            "DAC Playback Switch = ",
            "DAC Playback Volume = ",
            "Line Out Playback Volume = ",
            "Headphone Jack = out",
            "amp_enable = gpio-261 ( |allwinner,pa ) out hi",
            "jack_detect = gpio-259 ( |hp-det ) in lo IRQ",
            "default_sink = codec speaker",
            "sink_state = RUNNING",
            "sink_volume = 0 %",
            "streams = 4 (pocket-ui 1, retroarch 1, other-stream 2)",
            "wireplumber_files = 2 (other-file 2)",
            "pipewire_files = 1 (10-rg556-quantum.conf 1)",
        ] {
            assert!(section.contains(want), "{want:?} not in:\n{section}");
        }
        assert!(!section.contains("unknown"), "every control of the capture is read:\n{section}");
        // Stream and file names are the user's: a game title, a user name. Never in the report, by kind only.
        for private in ["Ys", "alice", "51-no-suspend", "laptop"] {
            assert!(!section.contains(private), "{private:?} in:\n{section}");
        }
        let bt = system("bluez_output.AC_80_0A_12_34_56.1");
        let bt = bt.split("[codec_audio]\n").nth(1).unwrap().split("\n\n").next().unwrap().to_string();
        assert!(bt.contains("default_sink = another output (Bluetooth, USB or HDMI)") && bt.contains("sink_volume = 40 %"), "{bt}");
        assert!(!bt.contains("AC_80") && !bt.contains("AC:80"), "no address: {bt}");
        // No Codec card (every other handheld): no section at all.
        std::fs::remove_dir_all(d.join("root/proc/asound")).unwrap();
        assert!(!system_txt(&src, NOW).contains("[codec_audio]"));
    }

    #[test]
    fn report_on_a_bare_pocket_still_says_what_is_missing() {
        let d = &tmp("bare");
        let src = Sources { data_dir: d.join("data"), live_log: d.join("x"), root: d.join("root"), storage: d.join("s"), battery: d.join("b"), pocket_core: d.join("pc"), out_dir: d.join("out"), card_dir: None, pactl: None, card_logs: None };
        let files = entries(&src, &[], NOW, &LOCAL);
        let readme = String::from_utf8_lossy(&files[0].1).into_owned();
        assert!(readme.contains("pocket-ui.log") && readme.contains("no crash recorded"), "{readme}");
        let system = String::from_utf8_lossy(&files.iter().find(|(n, _)| n == "system.txt").unwrap().1).into_owned();
        assert!(system.contains("rocknix = unknown") && system.contains("device = unknown"), "{system}");
        assert!(system.contains("device_profile = "), "pocket-ui's own view of the device: {system}");
        assert!(system.contains("[bluetooth_audio]\nno pactl here\n"), "says why there is no codec: {system}");
    }

    #[test]
    fn report_full_or_read_only_card_says_so() {
        assert_eq!(Failure::from_io(&std::io::Error::from_raw_os_error(libc::ENOSPC)), Failure::Full);
        assert_eq!(Failure::from_io(&std::io::Error::from_raw_os_error(libc::EROFS)), Failure::ReadOnly);
        assert!(Failure::Full.message().contains("full"));
        // A folder that can't be made (a file stands where it should be): an error, and nothing half written.
        let d = tmp("fail");
        std::fs::write(d.join("reports"), "a file").unwrap();
        let mut src = pocket(&d);
        src.out_dir = d.join("reports");
        assert!(write(&src, &[], NOW, &LOCAL).is_err());
    }

    #[cfg(unix)]
    #[test]
    fn report_defaults_to_roms_pocket_ui_reports_and_refuses_symlink_escapes() {
        use std::os::unix::fs::symlink;

        assert_eq!(DEFAULT_DIR, "/storage/roms/pocket-ui/reports");
        assert_eq!(SHARE_FOLDER, "pocket-ui/reports");
        assert!(WHERE.contains("roms/pocket-ui/reports"), "{WHERE}");
        assert!(WHERE_CARD.contains("roms/pocket-ui/reports"), "{WHERE_CARD}");

        // Creates roms/pocket-ui/reports cleanly when missing.
        let d = tmp("pocket-ui-default");
        let src = pocket(&d);
        assert!(!src.out_dir.exists());
        let saved = write(&src, &games(), NOW, &LOCAL).unwrap();
        assert_eq!(saved.path, d.join("roms/pocket-ui/reports").join(&saved.name));
        assert!(saved.path.is_file());

        // 1. Symlink at roms/pocket-ui -> outside must be refused; nothing written outside.
        let d1 = tmp("symlink-pocket-ui");
        let mut src1 = pocket(&d1);
        let outside1 = d1.join("outside");
        std::fs::create_dir_all(&outside1).unwrap();
        std::fs::create_dir_all(d1.join("roms")).unwrap();
        symlink(&outside1, d1.join("roms/pocket-ui")).unwrap();
        src1.out_dir = d1.join("roms/pocket-ui/reports");
        assert!(write(&src1, &games(), NOW, &LOCAL).is_err(), "symlinked pocket-ui dir must be refused");
        assert_eq!(std::fs::read_dir(&outside1).unwrap().count(), 0, "nothing escapes outside <roms>");

        // 2. Symlink at roms/pocket-ui/reports -> outside must be refused; nothing written outside.
        let d2 = tmp("symlink-reports");
        let mut src2 = pocket(&d2);
        let outside2 = d2.join("outside");
        std::fs::create_dir_all(&outside2).unwrap();
        std::fs::create_dir_all(d2.join("roms/pocket-ui")).unwrap();
        symlink(&outside2, d2.join("roms/pocket-ui/reports")).unwrap();
        src2.out_dir = d2.join("roms/pocket-ui/reports");
        assert!(write(&src2, &games(), NOW, &LOCAL).is_err(), "symlinked reports dir must be refused");
        assert_eq!(std::fs::read_dir(&outside2).unwrap().count(), 0, "nothing escapes outside <roms>");

        // 3. Symlink at roms itself -> outside must be refused; nothing written outside.
        let d3 = tmp("symlink-roms");
        let mut src3 = pocket(&d3);
        let outside3 = d3.join("outside");
        std::fs::create_dir_all(&outside3).unwrap();
        symlink(&outside3, d3.join("roms")).unwrap();
        src3.out_dir = d3.join("roms/pocket-ui/reports");
        assert!(write(&src3, &games(), NOW, &LOCAL).is_err(), "symlinked roms anchor must be refused");
        assert_eq!(std::fs::read_dir(&outside3).unwrap().count(), 0, "nothing escapes outside <roms>");

        // 4. Symlink on second-slot games card copy must be refused without blocking the primary report.
        let d4 = tmp("symlink-card");
        let mut src4 = pocket(&d4);
        let outside4 = d4.join("outside");
        std::fs::create_dir_all(&outside4).unwrap();
        std::fs::create_dir_all(d4.join("card")).unwrap();
        symlink(&outside4, d4.join("card/pocket-ui")).unwrap();
        src4.card_dir = Some(d4.join("card/pocket-ui/reports"));
        let saved4 = write(&src4, &games(), NOW, &LOCAL).unwrap();
        assert!(!saved4.on_card, "symlinked card/pocket-ui copy must be refused");
        assert!(saved4.path.is_file(), "primary report still succeeds");
        assert_eq!(std::fs::read_dir(&outside4).unwrap().count(), 0, "nothing escapes on card copy");
    }

    /// A player without a GitHub account must find the address wherever we say "report a problem": the device texts (all
    /// six languages), the manual and the repository pages. They spell the same address as `contact_address!`.
    #[test]
    fn contact_address_is_the_same_everywhere() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let mut missing = Vec::new();
        for lang in ["de", "es", "pt", "fr", "it"] {
            let tsv = std::fs::read_to_string(root.join(format!("assets/i18n/{lang}.tsv"))).unwrap();
            let lines = tsv.lines().filter(|l| l.contains(crate::CONTACT)).count();
            // The device texts that carry it: row help, attach, copied (the Source request offer has none).
            if lines < 3 { missing.push(format!("assets/i18n/{lang}.tsv has it on {lines} lines, wants 3")); }
            for l in tsv.lines().filter(|l| l.contains("@robbyczesany.com") && !l.contains(crate::CONTACT)) {
                missing.push(format!("{lang}.tsv: another address: {l}"));
            }
        }
        for file in ["README.md", "CONTRIBUTING.md", "SECURITY.md", "docs/user/troubleshooting.md", "docs/user/android-mvp.md", "assets/report-readme.txt"] {
            let text = std::fs::read_to_string(root.join(file)).unwrap();
            let has = text.contains(crate::CONTACT) || (file.ends_with("readme.txt") && text.contains("{contact}"));
            if !has { missing.push(format!("{file} lacks the address")); }
        }
        assert!(missing.is_empty(), "{missing:#?}");
    }
}
