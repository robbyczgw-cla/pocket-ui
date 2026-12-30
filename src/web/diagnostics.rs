//! A small support ZIP for the paired browser. The ordinary on-device report has a wider scope.

use std::path::{Path, PathBuf};

use serde_json::json;

use super::http::Response;
use crate::i18n::{self, Lang};

const LOG_TAIL: u64 = 256 << 10;
const MAX_EVENTS: usize = 200;

const NO_LOG: &str = "No shareable log entries yet.";
const NOT_AVAILABLE: &str = "Not available";
const LOG_VERSION: &str = "App version";
const LOG_DEVICE: &str = "Device model";
const LOG_SYSTEM: &str = "System";
const LOG_KERNEL: &str = "Kernel";
const LOG_FILESYSTEM: &str = "Filesystem";

pub(super) struct SystemFacts<'a> {
    pub version: &'a str,
    pub device: Option<&'a str>,
    pub system: Option<&'a str>,
    pub kernel: Option<&'a str>,
    pub filesystem: Option<&'a str>,
}

fn classify_event(message: &str) -> Option<&'static str> {
    const EVENTS: &[(&str, &str)] = &[
        ("first frame after ", "ui.first_frame"),
        ("library: status not saved: ", "storage.write_failed"),
        ("library: label not saved: ", "storage.write_failed"),
        ("library: hidden flags not saved: ", "storage.write_failed"),
        ("library: ", "library.read"),
        ("launch: game process started ", "game.started"),
        ("launch: no process: ", "game.launch_failed"),
        ("pocket-core couldn't start ", "game.launch_failed"),
        ("stall guard: game stopped responding;", "game.stalled"),
        ("audio: the stream failed;", "audio.stream_failed"),
        ("audio: new stream ", "audio.stream_reopened"),
        ("audio: no new stream;", "audio.stream_unavailable"),
        ("audio: output stalled;", "audio.output_stalled"),
        ("covers: ", "covers.finished"),
        ("sleep: suspending", "sleep.suspending"),
        ("sleep: woke after ", "sleep.woke"),
        ("sleep: not suspended, ", "sleep.suspend_failed"),
        ("sleep: couldn't run suspend: ", "sleep.suspend_failed"),
        ("sleep: suspend blocked ", "sleep.suspend_blocked"),
        ("sleep: couldn't switch off after sleeping;", "sleep.poweroff_failed"),
        ("fsutil: the SD card refused a save", "storage.write_failed"),
        ("fsutil: the card writer still has ", "storage.write_stalled"),
        ("fsutil: no usable backup of ", "storage.file_damaged"),
        ("settings: can't save ", "storage.write_failed"),
        ("settings: not saved,", "storage.write_failed"),
        ("favorites: not saved: ", "storage.write_failed"),
        ("play log: not written yet ", "storage.play_log_failed"),
        ("play log: can't compact: ", "storage.play_log_failed"),
        ("play log: not everything is on the card at exit", "storage.play_log_failed"),
        ("play log: still writing at exit;", "storage.play_log_failed"),
        ("battery save: not on the card as written", "save.battery_failed"),
        ("exit save not confirmed ", "save.exit_unconfirmed"),
        ("game exit: no confirmed exit save;", "save.exit_unconfirmed"),
        ("not saved ", "save.state_failed"),
        ("not loaded ", "save.load_failed"),
        ("couldn't load ", "save.load_failed"),
        ("save_history: startup recovery failed: ", "save.recovery_failed"),
        ("web: upload in pieces refused at the end ", "upload.refused"),
        ("web: upload in pieces stopped at ", "upload.failed"),
        ("web: upload in pieces cancelled", "upload.cancelled"),
        ("phone upload: refused ", "upload.refused"),
        ("phone upload: stopped in pieces at ", "upload.failed"),
        ("phone upload: cancelled in pieces", "upload.cancelled"),
        ("web: can't listen on ", "web.listen_failed"),
        ("web: can't save ", "web.save_failed"),
        ("web: the paired browser couldn't be saved", "web.save_failed"),
        ("web: migration bundle live reload failed: ", "web.restore_failed"),
        ("update: source ", "update.source_failed"),
        ("update: no frame within ", "update.rollback"),
        ("update: this version's player doesn't start", "update.rollback"),
        ("update hint: ", "update.check_failed"),
        ("sync: can't save ", "sync.save_failed"),
        ("sync: could not resume folders after restore: ", "sync.resume_failed"),
        ("sync: resuming the folders held while playing: ", "sync.resume_failed"),
        ("sync: resuming folders left paused: ", "sync.resume_failed"),
        ("sync: pausing the folders of the running game: ", "sync.pause_failed"),
        ("library sync: not saved: ", "sync.library_save_failed"),
        ("library sync: no thread;", "sync.library_failed"),
        ("pocket-sync: record not written: ", "sync.write_failed"),
        ("wifi: connection failed: ", "wifi.connect_failed"),
    ];
    if message.starts_with("thread '") && message.contains("' panicked at ") {
        return Some("process.panic");
    }
    if message.starts_with("fsutil: ") {
        if message.contains(" not saved: ") {
            return Some("storage.write_failed");
        }
        if message.contains(" is damaged")
            || message.contains(" is unreadable (")
            || message.contains(" can't be read now")
        {
            return Some("storage.file_damaged");
        }
    }
    if message.starts_with("web: ") && message.contains(" can't be restored here: ") {
        return Some("web.restore_failed");
    }
    if message.starts_with("update: system ") && message.contains(" refused: ") {
        return Some("update.system_refused");
    }
    EVENTS.iter().find_map(|(prefix, event)| message.starts_with(prefix).then_some(*event))
}

/// Only emit event names we define here. Raw text, timestamps, paths, pairing events, and values in the original
/// lines never travel. This also covers unlabeled credentials, credentials split across lines, and arbitrary text
/// from other programs that write to the same log.
fn events(raw: &str) -> Vec<&'static str> {
    let mut last = raw.lines().rev().filter_map(|line| {
        // The on-card copy begins each line with the uptime. Drop it without copying it into the output.
        let message = line.split_once("] ").filter(|(stamp, _)| {
            stamp.strip_prefix('[').is_some_and(|s| s.trim().bytes().all(|b| b.is_ascii_digit() || b == b'.'))
        }).map_or(line, |(_, message)| message);
        classify_event(message)
    }).take(MAX_EVENTS).collect::<Vec<_>>();
    last.reverse();
    last
}

pub(super) fn log_events(data: &Path, live: &Path) -> Vec<&'static str> {
    let card = data.join(crate::logs::DIR_NAME).join(crate::logs::UI_LOG);
    for path in [&card, live] {
        if !std::fs::metadata(path).is_ok_and(|m| m.is_file()) {
            continue;
        }
        if let Some(raw) = crate::report::tail(path, LOG_TAIL) {
            let entries = events(&raw);
            if !entries.is_empty() {
                return entries;
            }
        }
    }
    Vec::new()
}

fn read_events(data: &Path) -> Vec<&'static str> {
    let live = std::env::var_os("POCKETUI_LOG").map_or_else(|| PathBuf::from("/var/log/pocket-ui.log"), PathBuf::from);
    log_events(data, &live)
}

fn device_model() -> Option<&'static str> {
    crate::device::current().model.map(|model| model.name())
}

/// Extracts only a 2- or 3-group numeric version head (`X.Y` or `X.Y.Z`, each group 1..=4 ASCII digits),
/// optionally followed by `-` or `+` (whose suffix is discarded). Rejects 4-octet dotted numbers like `8.8.8.8`.
fn numeric_version_head(token: &str) -> Option<&str> {
    let head_len = token.bytes().take_while(|b| b.is_ascii_digit() || *b == b'.').count();
    let (head, rest) = token.split_at(head_len);
    if !rest.is_empty() && !matches!(rest.as_bytes()[0], b'-' | b'+') {
        return None;
    }
    let mut count = 0usize;
    for part in head.split('.') {
        count += 1;
        if count > 3 || part.is_empty() || part.len() > 4 || !part.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
    }
    (count == 2 || count == 3).then_some(head)
}

#[cfg(any(target_os = "linux", test))]
fn is_yyyymmdd(token: &str) -> bool {
    if token.len() != 8 || !token.bytes().all(|b| b.is_ascii_digit()) {
        return false;
    }
    let Ok(year) = token[0..4].parse::<u16>() else { return false };
    let Ok(month) = token[4..6].parse::<u8>() else { return false };
    let Ok(day) = token[6..8].parse::<u8>() else { return false };
    (1990..=2100).contains(&year) && (1..=12).contains(&month) && (1..=31).contains(&day)
}

#[cfg(any(target_os = "linux", test))]
fn safe_os_version(raw: &str) -> Option<String> {
    let token = raw.split_whitespace().next()?;
    let digits_len = token.bytes().take_while(|b| b.is_ascii_digit()).count();
    let (digits, after_digits) = token.split_at(digits_len);
    if is_yyyymmdd(digits) && (after_digits.is_empty() || matches!(after_digits.as_bytes()[0], b'-' | b'+')) {
        return Some(digits.to_string());
    }
    numeric_version_head(token).map(str::to_string)
}

/// Maps an `/etc/os-release` OS name to a fixed allowlisted label; free text never travels.
#[cfg(any(target_os = "linux", test))]
fn match_os_name(raw: &str) -> Option<&'static str> {
    const ALLOWLIST: &[(&str, &str)] = &[
        ("baseos", "BaseOS"),
        ("paperplaneos", "PaperPlaneOS"),
        ("rocknix", "ROCKNIX"),
        ("darkos", "dArkOS"),
        ("trimui", "TrimUI"),
        ("tinalinux", "TinaLinux"),
        ("ubuntu", "Ubuntu"),
        ("debian", "Debian"),
        ("fedora", "Fedora"),
        ("arch", "Arch"),
        ("android", "Android"),
        ("linux", "Linux"),
    ];
    let tokens: Vec<String> = raw
        .split(|c: char| !c.is_ascii_alphanumeric())
        .filter(|t| !t.is_empty())
        .map(|t| t.to_ascii_lowercase())
        .collect();
    if tokens.is_empty() {
        return None;
    }
    if tokens.windows(2).any(|w| w[0] == "paperplane" && w[1] == "os") {
        return Some("PaperPlaneOS");
    }
    if tokens.windows(2).any(|w| w[0] == "tina" && w[1] == "linux") {
        return Some("TinaLinux");
    }
    ALLOWLIST.iter().find_map(|(needle, canonical)| {
        tokens.iter().any(|t| t == needle).then_some(*canonical)
    })
}

#[cfg(any(target_os = "linux", test))]
pub(super) fn os_info_at(root: &Path) -> Option<String> {
    if let Some(version) = crate::update::system::version_at(root) {
        return Some(match safe_os_version(&version) {
            Some(safe) => format!("BaseOS {safe}"),
            None => "BaseOS".to_string(),
        });
    }
    let os = std::fs::read_to_string(root.join("etc/os-release")).ok()?;
    let name = ["OS_NAME", "NAME", "ID"]
        .iter()
        .find_map(|k| crate::update::os_release_field(&os, k))
        .and_then(|v| match_os_name(&v))?;
    let version = ["OS_VERSION", "VERSION", "VERSION_ID"]
        .iter()
        .find_map(|k| crate::update::os_release_field(&os, k))
        .and_then(|v| safe_os_version(&v));
    Some(match version {
        Some(v) => format!("{name} {v}"),
        None => name.to_string(),
    })
}

fn system_info() -> Option<String> {
    #[cfg(target_os = "android")]
    {
        Some("Android".to_string())
    }
    #[cfg(target_os = "linux")]
    {
        os_info_at(Path::new("/")).or_else(|| Some("Linux".to_string()))
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        None
    }
}

pub(super) fn kernel_at(root: &Path) -> Option<String> {
    let raw = std::fs::read_to_string(root.join("proc/sys/kernel/osrelease")).ok()?;
    let token = raw.trim_matches(|c: char| c.is_whitespace() || c == '\0').split_whitespace().next()?;
    let token = token.trim_matches('\0');
    numeric_version_head(token).map(str::to_string)
}

fn kernel_info() -> Option<String> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        kernel_at(Path::new("/"))
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        None
    }
}

pub(super) fn fs_type_name(f_type: u64) -> &'static str {
    // Mask to 32 bits because statfs::f_type is signed 32-bit on some 32-bit Linux/Android targets
    // and would sign-extend constants with bit 31 set (such as btrfs and f2fs) when cast to u64.
    match f_type & 0xffff_ffff {
        0x0000_ef53 => "ext4",
        0x0000_4d44 => "vfat",
        0x2011_bab0 => "exfat",
        0xf2f5_2010 => "f2fs",
        0x9123_683e => "btrfs",
        0x6573_5546 => "fuse",
        0x0102_1994 => "tmpfs",
        0x5346_544e | 0x7366_746e => "ntfs",
        0x794c_7630 => "overlay",
        _ => "other",
    }
}

pub(super) fn filesystem_of(path: &Path) -> Option<&'static str> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::os::unix::ffi::OsStrExt;
        let c_path = std::ffi::CString::new(path.as_os_str().as_bytes()).ok()?;
        // SAFETY: zeroed statfs is valid and statfs(2) only writes into it.
        let mut st: libc::statfs = unsafe { std::mem::zeroed() };
        if unsafe { libc::statfs(c_path.as_ptr(), &mut st) } != 0 {
            return None;
        }
        Some(fs_type_name(st.f_type as u64))
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        let _ = path;
        None
    }
}

pub(super) fn entries(facts: &SystemFacts<'_>, log: &[&str], lang: Lang) -> Vec<(String, Vec<u8>)> {
    let tr = |s| i18n::tr_in(lang, s);
    let fallback = |value: Option<&str>| value.map(str::to_owned).unwrap_or_else(|| tr(NOT_AVAILABLE));
    let system = format!(
        "{}: {}\n{}: {}\n{}: {}\n{}: {}\n{}: {}\n",
        tr(LOG_VERSION),
        facts.version,
        tr(LOG_DEVICE),
        fallback(facts.device),
        tr(LOG_SYSTEM),
        fallback(facts.system),
        tr(LOG_KERNEL),
        fallback(facts.kernel),
        tr(LOG_FILESYSTEM),
        fallback(facts.filesystem),
    );
    let mut log = if log.is_empty() { tr(NO_LOG) } else { log.join("\n") };
    log.push('\n');
    vec![("system.txt".into(), system.into_bytes()), ("pocket-ui.log".into(), log.into_bytes())]
}

pub(super) fn status(data: &Path) -> Response {
    Response::json(200, &json!({
        "version": crate::update::app_version(),
        "device": device_model(),
        "hasLog": !read_events(data).is_empty(),
    }))
}

pub(super) fn download(data: &Path) -> Response {
    let system = system_info();
    let kernel = kernel_info();
    let facts = SystemFacts {
        version: crate::update::app_version(),
        device: device_model(),
        system: system.as_deref(),
        kernel: kernel.as_deref(),
        filesystem: filesystem_of(data),
    };
    let files = entries(&facts, &read_events(data), i18n::current());
    let bytes = crate::report::zip(&files, &crate::screenshot::Stamp::now());
    Response::new(200, "application/zip", bytes)
        .with("Content-Disposition", "attachment; filename=\"pocket-diagnostics.zip\"")
}
