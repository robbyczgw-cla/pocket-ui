//! Updates from our own signed channel: one `update.json` (+ `update.json.sig`, signed with the
//! store key) lists the newest app and OS release.
//!
//! App (pocket-ui + pocket-core), installed live:
//!   <root>/releases/<version>/   unpacked release, checked with `--version` before use
//!   <root>/current -> releases/<version>   switched with one rename, so it is never half-updated
//!   <root>/previous -> the version before; <root>/pocket-ui and pocket-core link into current/
//!   <root>/update-pending        written on install, removed once the new version has shown its first picture and settled.
//!   <root>/known-good -> the last version that ran `POCKETUI_STABLE_SECS` with a picture (set by run-pocket-ui.sh);
//!   the launcher goes back to it when another version keeps crashing, so `prune` keeps it.
//! pocket-ui then exits with `RESTART_CODE`; run-pocket-ui.sh starts it again and switches back
//! to `previous` if the new version dies while update-pending is still there. A new version that
//! hangs instead of dying is killed by `watch_health` (exit `WATCHDOG_EXIT`), which has the same effect.
//!
//! OS (KERNEL + SYSTEM as a ROCKNIX-style .tar), installed by the initramfs on the next start:
//! the tar is placed in /storage/.update only after its SYSTEM has been opened and checked. The
//! initramfs runs the new SYSTEM's usr/share/bootloader/update.sh, and ROCKNIX's calls `updateabl`,
//! which rewrites the ABL in the Mini V2's internal storage, the bootloader Android depends on.
//! So any update that ships `updateabl` or touches bootloaders or partitions is refused. The new system must also
//! still have what pocket-ui and pocket-core need to run (`os_compat`): an update that would break them is refused,
//! one that only loses something (Wi-Fi tools, a core) is staged with a note. `pocket-ui --check-os-update <tar|SYSTEM|
//! dir>` runs the same checks without staging anything (`check_os_update_cli`).

use std::ffi::OsString;
use std::io::Read;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
#[cfg(test)]
use std::sync::Arc;
use std::time::{Duration, Instant};


use crate::os_compat::{self, Needs, System};
use crate::store;

pub mod cheats;
mod image_files;

pub const APP_ROOT: &str = "/storage/pocket-ui";

/// The installed releases' folder the launcher keeps its notes in: `APP_ROOT`, or under POCKETUI_MOCK the launcher's own
/// POCKETUI_ROOT (deploy/run-pocket-ui.sh), so a journey runs the launcher and this program on one throwaway card.
pub fn app_root() -> PathBuf {
    match std::env::var_os("POCKETUI_ROOT").filter(|r| !r.is_empty() && std::env::var_os("POCKETUI_MOCK").is_some()) {
        Some(root) => PathBuf::from(root),
        None => PathBuf::from(APP_ROOT),
    }
}
/// Where the initramfs looks for updates.
pub const OS_UPDATE_DIR: &str = "/storage/.update";
/// In OS_UPDATE_DIR: "<sha256>  <tar name>" of the update `stage_os` checked. The SD image's initramfs hook installs
/// nothing else (deploy/image/mount-storage.sh); ROCKNIX's own cleanup removes it with the tar.
pub const OS_APPROVAL: &str = ".pocket-ui-approved";
/// Downloads and checks happen here, so a half-checked file is never where the initramfs looks.
const OS_STAGING: &str = "/storage/.pocket-update";
/// pocket-ui's exit code asking run-pocket-ui.sh to start it again.
pub const RESTART_CODE: i32 = 75;
/// A freshly installed version that has not presented a frame this long after it started is
/// hanging; it exits with `WATCHDOG_EXIT` so that run-pocket-ui.sh switches back to `previous`.
pub const WATCHDOG_AFTER: Duration = Duration::from_secs(20);
/// Neither 0 nor `RESTART_CODE`: those are the two codes that run-pocket-ui.sh does not roll back on.
pub const WATCHDOG_EXIT: i32 = 124;
/// A running update keeps auto-sleep off for at most this long (curl's timeouts end a stalled
/// download long before; this is the cap for everything else).
pub const BUSY_BLOCKS_SLEEP_FOR: Duration = Duration::from_secs(30 * 60);
/// The public channel (docs/UPDATE-CHANNEL.md): the signed list on pocketui.xyz, the files it names on GitHub
/// Releases. settings.json `update_url` overrides it (`file://` for tests and the device test).
pub const DEFAULT_URL: &str = "https://pocketui.xyz/updates/stable/update.json";

pub use crate::update_channel::{
    Release, Manifest, UpdateChannel,
    BETA_FEED_BASE, BETA_URL_STABLE, BETA_URL_BRICK, BETA_URL_DARKOS, BETA_URL_BASEOS, BETA_URL_ANDROID,
    beta_url_for, fetch_channel, select_newer, newer, resolve, parse_manifest,
};

/// Cargo.toml's version, or POCKETUI_VERSION at build time (scripts/release-app.sh sets it).
pub fn app_version() -> &'static str {
    option_env!("POCKETUI_VERSION").unwrap_or(env!("CARGO_PKG_VERSION"))
}

/// The version the player reads on About, Settings' About row and Updates. On Android's handheld view that is the APK's
/// (`android_version_name`, "0.4.0-android.3"), not this library's Cargo version: Android's list and installer compare and
/// replace the APK, so the Updates page there offers by this version (`app_update_hint`).
pub fn shown_version() -> &'static str {
    if crate::device::android_profile() { crate::update_channel::android_version_name() } else { app_version() }
}

/// The Brick's earlier numbered builds are `<release>-brick.<n>` from update 6 on (0.1.14-brick.6): the release they are built on, then the
/// build's number. Older ones (0.1.11-brick.202611032041, a date) and anything else: None, shown as they are. `newer` still
/// compares the raw strings: 0.1.14-brick.6 is newer than 0.1.11-brick.202611032041 (14 > 11 comes first).
#[cfg(feature = "brick")]
fn brick_numbered_build(v: &str) -> Option<(&str, u32)> {
    let (base, n) = v.split_once("-brick.")?;
    let n = n.parse().ok().filter(|n| *n < 10_000)?;
    Some((base, n))
}

/// A version in a short row; keep the installed version identifier, including older numbered builds.
#[cfg(feature = "brick")]
pub fn brick_short(v: &str) -> String {
    v.to_string()
}

/// The installed version on About, with the device name. Earlier numbered builds keep their exact identifier.
#[cfg(feature = "brick")]
pub fn brick_long(v: &str) -> String {
    // The same build also runs on a Smart Pro and on Anbernic's handhelds, and says so.
    match crate::device::current().name_or_brick() {
        Some(name) if brick_numbered_build(v).is_some() || !v.contains('-') => format!("{v} for {name}"),
        _ => v.to_string(),
    }
}

/// Why app OTA ordering is unavailable for a build without a release stamp.
pub const DEVELOPMENT_BUILD: &str = "Development build: install a release package to use app updates.";

/// A release build: the release scripts (`release-app.sh`, `make-image*.sh`, `make-*-install.sh`) set
/// POCKETUI_VERSION. A build from main or a branch (`dev.sh`, the artifact worker, tests) does not; its Cargo.toml
/// version lags the released ones.
pub fn release_build() -> bool {
    option_env!("POCKETUI_VERSION").is_some()
}

/// The programs this module runs; tests substitute scripts for them.
struct Tools<'a> {
    curl: &'a str,
    unsquashfs: &'a str,
    /// curl's `--proto`: the schemes a list or a download may use (and the only ones `scheme_allowed` lets through).
    protocols: &'a str,
    /// curl's `--proto-redir`: where a redirect may lead. GitHub Releases answers with a redirect to its download
    /// host, so redirects are followed (`-L`), but only to https.
    redirects: &'a str,
    no_progress: Duration,
    source_timeout: Duration,
    /// Android: a file comes through the Activity's HTTPS (`platform::http::download_file`), never curl, which Android
    /// doesn't have (the starter pack failed with "No such file or directory"). None: curl.
    bridge: Option<Bridge>,
}

/// One file download outside curl: url, destination (continued when part of it is there), its exact size, and a file
/// whose appearance stops it.
type Bridge = fn(&str, &Path, u64, &Path) -> Result<(), String>;

/// The bridge this build downloads through: Android's HTTPS on Android, curl elsewhere.
#[cfg(target_os = "android")]
const BRIDGE: Option<Bridge> = Some(crate::platform::http::download_file);
#[cfg(not(target_os = "android"))]
const BRIDGE: Option<Bridge> = None;

/// https only, and `file://` for a channel on the card (tests, the device test). Never plain http, not even after a
/// redirect: the list is signed and every file hashed, but a network that can rewrite http could still stall or
/// feed an old list.
const TOOLS: Tools<'static> = Tools {
    curl: "curl",
    unsquashfs: "unsquashfs",
    protocols: "=https,file",
    redirects: "=https",
    no_progress: Duration::from_secs(30),
    source_timeout: Duration::from_secs(5 * 60),
    bridge: BRIDGE,
};

/// Whether `url`'s scheme is one of `protocols` (curl's `--proto` syntax, `=https,file`).
fn scheme_allowed(protocols: &str, url: &str) -> bool {
    let Some((scheme, _)) = url.split_once("://") else { return false };
    protocols.trim_start_matches('=').split(',').any(|p| p.eq_ignore_ascii_case(scheme))
}

/// The arguments every curl call of this module starts with.
fn curl_base(tools: &Tools) -> Vec<OsString> {
    ["-fsSL", "--proto", tools.protocols, "--proto-redir", tools.redirects]
        .iter()
        .map(OsString::from)
        .collect()
}

/// curl's exit code 1, "unsupported protocol": a redirect to plain http (or another scheme `--proto-redir` forbids).
const CURL_PROTOCOL: i32 = 1;
/// curl's exit code 22 with `-f`: the server answered 404 (or another error status).
const CURL_HTTP_ERROR: i32 = 22;

const NOT_HTTPS: &str = "The update server sent an address that isn't https. Nothing was changed.";
const DAMAGED: &str = "Download failed verification. Nothing was installed.";
/// curl's exit code 23: it could not write what it got, which on the device is a full SD card.
const CURL_WRITE_ERROR: i32 = 23;
const CARD_WRITE: &str = "The update couldn't be saved: the SD card is full or can't be written. Nothing was installed.";
const TOO_SLOW: &str = "The download is too slow on this network. Nothing was installed. Try again on a faster Wi-Fi.";
/// curl's TLS failures: the server's certificate can't be checked (60), the secure connection can't be set up (35).
/// With a clock in the past (a flat battery, no network time yet) every certificate looks not valid yet.
const CURL_TLS: [i32; 2] = [35, 60];
const CLOCK_WRONG: &str = "The clock looks wrong, so the update server can't be checked. Set it in Settings › System › Advanced › Time, or wait for network time over Wi-Fi.";

/// [`CLOCK_WRONG`] in the dArkOS port: the clock is dArkOS's (no Time row there).
const CLOCK_WRONG_DARKOS: &str = "The clock looks wrong, so the update server can't be checked. Set it in dArkOS, or wait for network time over Wi-Fi.";

/// The clock, when it is clearly wrong and curl's secure connection failed (exit `code`).
fn clock_reason(code: Option<i32>, clock_wrong: bool) -> Option<&'static str> {
    code.filter(|c| clock_wrong && CURL_TLS.contains(c)).map(|_| if crate::device::darkos_port() { CLOCK_WRONG_DARKOS } else { CLOCK_WRONG })
}

/// What a failed connection says: the clock (`clock_reason`), else `generic` (or the network's sign-in page).
fn unreachable_because(code: Option<i32>, generic: &str) -> String {
    clock_reason(code, clock_wrong()).map_or_else(|| no_wifi_here(generic).map_or_else(|| crate::net_check::refine(generic), String::from), String::from)
}

/// A handheld without a Wi-Fi chip (the R36S, the RG28XX: `device::Device::has_wifi`) and no network up (no USB Wi-Fi
/// stick or cable connected): "Check Wi-Fi" would send the player looking for something the device doesn't have. It says
/// what works instead: the update file on the card (`card`).
pub const NO_WIFI_HERE: &str = "No Wi-Fi on this handheld: put the update file from pocketui.xyz/install on the card, then choose Look on the card.";

fn no_wifi_here(generic: &str) -> Option<&'static str> {
    // `no_wifi_chip`: dArkOS's own Wi-Fi counts (`darkos::wifi_here`), there "Check Wi-Fi" is the right advice.
    no_wifi_for(generic, !crate::device::no_wifi_chip(), crate::wifi::ip().is_some())
}

fn no_wifi_for(generic: &str, has_wifi: bool, online: bool) -> Option<&'static str> {
    (generic.contains("Check Wi-Fi") && !has_wifi && !online).then_some(NO_WIFI_HERE)
}

/// The clock is before this build or 2026 (`clock_check`).
fn clock_wrong() -> bool {
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    crate::clock_check::looks_wrong(now, crate::clock_check::built_unix())
}

/// The SD card has room for an app update of `size` bytes of which `have` are downloaded already: the rest of the download,
/// the unpacked programs (about three times the .tar.gz) and `APP_SPARE` left over, so the update never fills the card
/// that the next save needs. `free`: None where it can't be asked.
fn room_for_app(size: u64, have: u64, free: Option<u64>) -> Result<(), String> {
    let needed = size.saturating_sub(have) + size.saturating_mul(APP_UNPACKED_FACTOR) + APP_SPARE;
    match free {
        Some(free) if free < needed => Err(card_full(needed - free)),
        _ => Ok(()),
    }
}

/// The unpacked programs of an app update next to its .tar.gz, for `room_for_app` (the list has no unpacked size).
const APP_UNPACKED_FACTOR: u64 = 3;
/// Kept free on the card besides: a full card stops saves and logs.
const APP_SPARE: u64 = 32 << 20;

pub fn card_full(needed: u64) -> String {
    format!("The SD card is too full for this update: it needs {} MB more. Nothing was changed.", needed.div_ceil(1 << 20))
}

mod runtime;
pub mod payload;
pub mod observation;
pub mod card;
pub mod system;
pub use runtime::{time_left, BytesScope, Cancel, CancelBoundary, Download, Step, WorkerPhase, WorkerSnapshot};

/// A channel inside a tailnet (a `*.ts.net` name: the Brick card's private channel, docs/TRIMUI-BRICK-REMOTE.md) is reached
/// through Tailscale's local proxy (`proxy`, from POCKETUI_TS_PROXY): with userspace networking nothing else on the device
/// can reach the tailnet, and MagicDNS names are only known to Tailscale. Every other address goes as it always did.
#[cfg(feature = "brick")]
fn proxy_args(url: &str, proxy: Option<&str>) -> Vec<OsString> {
    let host = url.split_once("://").map_or("", |(_, rest)| rest.split(['/', ':', '?']).next().unwrap_or(""));
    match proxy.filter(|p| !p.is_empty()) {
        Some(p) if host.to_ascii_lowercase().ends_with(".ts.net") => vec!["--proxy".into(), p.into()],
        _ => Vec::new(),
    }
}

/// Only a `--features brick` build reads it: the ROCKNIX builds fetch exactly as before.
#[cfg(feature = "brick")]
fn ts_proxy() -> Option<String> {
    std::env::var("POCKETUI_TS_PROXY").ok()
}

/// What a failed connection says: for a channel in the tailnet, that it goes over Tailscale; else as everywhere
/// (`unreachable_because`: a wrong clock named).
#[cfg(feature = "brick")]
fn unreachable(url: &str, code: Option<i32>, wifi: &str) -> String {
    if proxy_args(url, Some("x")).is_empty() {
        unreachable_because(code, wifi)
    } else {
        "Couldn't reach the update server over Tailscale. Is Tailscale on and connected?".into()
    }
}

#[cfg(not(feature = "brick"))]
fn fetch(tools: &Tools, url: &str) -> Result<Vec<u8>, String> {
    if !scheme_allowed(tools.protocols, url) {
        return Err("The update address has to start with https://. Nothing was changed.".into());
    }
    let out = Command::new(tools.curl).args(curl_base(tools)).args(["--connect-timeout", "15", "--max-time", "60", url]).output().map_err(|e| e.to_string())?;
    match out.status.code() {
        _ if out.status.success() => Ok(out.stdout),
        // The server is there but has no list (not published yet, or a wrong `update_url`): not a Wi-Fi problem.
        Some(CURL_HTTP_ERROR) => Err("No updates published yet. A new version installs like the first one; your games and settings stay.".into()),
        Some(CURL_PROTOCOL) => Err(NOT_HTTPS.into()),
        code => Err(unreachable_because(code, "Couldn't reach the update server. Check Wi-Fi.")),
    }
}

#[cfg(feature = "brick")]
fn fetch(tools: &Tools, url: &str) -> Result<Vec<u8>, String> {
    if !scheme_allowed(tools.protocols, url) {
        return Err("The update address has to start with https://. Nothing was changed.".into());
    }
    let out = Command::new(tools.curl)
        .args(curl_base(tools))
        .args(proxy_args(url, ts_proxy().as_deref()))
        .args(["--connect-timeout", "15", "--max-time", "60", url])
        .output()
        .map_err(|e| e.to_string())?;
    match out.status.code() {
        _ if out.status.success() => Ok(out.stdout),
        // The server is there but has no list (not published yet, or a wrong `update_url`): not a Wi-Fi problem.
        Some(CURL_HTTP_ERROR) => Err("No updates published yet. A new version installs like the first one; your games and settings stay.".into()),
        Some(CURL_PROTOCOL) => Err(NOT_HTTPS.into()),
        code => Err(unreachable(url, code, "Couldn't reach the update server. Check Wi-Fi.")),
    }
}

#[cfg(feature = "brick")]
pub(crate) const DISABLED: &str = "Updates are disabled on this system.";

/// Downloads and verifies update.json; an unsigned or tampered file is an error.
pub fn fetch_manifest(url: &str) -> Result<Manifest, String> {
    fetch_manifest_with(&TOOLS, url, &store::PUBLIC_KEY)
}

/// Quietly fetches the small per-family release manifest asset so GitHub's per-asset download count records
/// anonymous device-family + version totals. Strictly HTTPS, tightly bounded, and fails silently.
pub fn send_usage_ping(url: &str) -> bool {
    send_usage_ping_with(&TOOLS, url, "=https", "=https")
}

fn send_usage_ping_with(tools: &Tools, url: &str, protocols: &str, redirects: &str) -> bool {
    if !scheme_allowed(protocols, url) {
        return false;
    }
    Command::new(tools.curl)
        .args([
            "-q",
            "-fsSL",
            "--proto", protocols,
            "--proto-redir", redirects,
            "--connect-timeout", "5",
            "--max-time", "10",
            "--max-filesize", "4096",
            url,
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .is_ok_and(|s| s.success())
}

fn fetch_manifest_with(tools: &Tools, url: &str, key: &[u8; 32]) -> Result<Manifest, String> {
    #[cfg(feature = "brick")]
    if crate::paperplane::host() { return Err(DISABLED.into()); }
    let json = fetch(tools, url)?;
    let sig = fetch(tools, &format!("{url}.sig")).map_err(|e| {
        if e.starts_with("No updates published yet.") { crate::update_channel::NOT_SIGNED.to_string() } else { e }
    })?;
    let manifest = parse_manifest(&json, &String::from_utf8_lossy(&sig), key)?;
    #[cfg(feature = "brick")]
    if crate::darkos::host() { return darkos_manifest(&json, manifest); }
    #[cfg(feature = "brick")]
    if crate::baseos::host() { return baseos_manifest(&json, manifest); }
    Ok(manifest)
}

/// Only a BaseOS list may supply its app and optional A/B update. The older
/// image channel is incompatible with these cards.
#[cfg(feature = "brick")]
fn baseos_manifest(json: &[u8], mut manifest: Manifest) -> Result<Manifest, String> {
    let value: serde_json::Value = serde_json::from_slice(json).map_err(|e| e.to_string())?;
    if value.get("target").and_then(|v| v.as_str()) != Some(BASEOS_TARGET) || manifest.format != 1 || manifest.os.is_some() {
        return Err("This update list is not for pocket-ui on BaseOS. Nothing was changed.".into());
    }
    // Filter each signed list before comparing versions across channels. A limited
    // rollout for another model must not eclipse this model's stable offer.
    manifest.system = manifest.system.and_then(system::select);
    Ok(manifest)
}

/// A separate signed channel may update only the port; never interpret a firmware offer here.
#[cfg(feature = "brick")]
fn darkos_manifest(json: &[u8], manifest: Manifest) -> Result<Manifest, String> {
    let value: serde_json::Value = serde_json::from_slice(json).map_err(|e| e.to_string())?;
    if value.get("target").and_then(|v| v.as_str()) != Some("darkos-port") || manifest.format != 1 || manifest.os.is_some() {
        return Err("This update list is not for the dArkOS port. Nothing was changed.".into());
    }
    Ok(manifest)
}

/// One bounded attempt. Retries belong to the signed source list, so a blocked host cannot
/// consume all the time before the alternate host is tried. The worker also watches actual byte growth.
fn download_args(tools: &Tools, url: &str, dest: &Path, max_size: u64) -> Vec<OsString> {
    let mut args = curl_base(tools);
    #[cfg(feature = "brick")]
    args.extend(proxy_args(url, ts_proxy().as_deref()));
    args.extend(["-C", "-", "--connect-timeout", "20", "--speed-limit", "1", "--speed-time", "30"].iter().map(OsString::from));
    // curl's own limit only backs up the worker's (`download`), which ends a source first and says why.
    args.push("--max-time".into());
    args.push((source_deadline(tools, max_size).as_secs() + 10).to_string().into());
    if max_size > 0 {
        args.push("--max-filesize".into());
        args.push(max_size.to_string().into());
    }
    args.push("-o".into());
    args.push(dest.into());
    args.push(url.into());
    args
}

/// The slowest average a source may keep up for a whole file (the 10 KB/s curl's `--speed-limit` held before
/// 0.3): a source gets `source_timeout` plus the file's size at that rate. A flat five minutes cut every system
/// update (1.5 GB) and, on weak Wi-Fi, even the app, and the next source started again from nothing.
const MIN_AVERAGE: u64 = 10 * 1024;

/// How long one source may take for a file of `size` bytes (0: unknown, `source_timeout` alone).
fn source_deadline(tools: &Tools, size: u64) -> Duration {
    tools.source_timeout + Duration::from_secs(size / MIN_AVERAGE)
}

/// Downloads to `dest` with curl (resuming a partial file), reporting bytes so far to `progress`.
fn download(tools: &Tools, url: &str, dest: &Path, max_size: u64, cancel: &Cancel, progress: &dyn Fn(u64)) -> Result<(), String> {
    if let Some(dir) = dest.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    if let Some(bridge) = tools.bridge {
        return bridged(bridge, url, dest, max_size, cancel, progress);
    }
    // A program file that is still open for writing somewhere (a forked process that hasn't exec'd yet) makes exec
    // fail with ETXTBSY for a moment. Only a safeguard: the tests write their fake curl so that this can't happen
    // (`testutil::write_executable`).
    let mut tries = 0;
    let mut child = loop {
        match Command::new(tools.curl)
            .args(download_args(tools, url, dest, max_size))
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()
        {
            Err(e) if e.raw_os_error() == Some(libc::ETXTBSY) && tries < 100 => tries += 1,
            spawned => break spawned.map_err(|e| e.to_string())?,
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let started = Instant::now();
    let deadline = source_deadline(tools, max_size);
    let mut grew_at = started;
    let mut high_water = std::fs::metadata(dest).map_or(0, |m| m.len());
    let too_large = || "The download is larger than announced. Nothing was installed.".to_string();
    loop {
        if let Some(status) = child.try_wait().map_err(|e| e.to_string())? {
            progress(std::fs::metadata(dest).map_or(0, |m| m.len()));
            // 33: the server can't resume, but the file is already complete. 63: curl's --max-filesize.
            return match status.code() {
                _ if status.success() => Ok(()),
                Some(33) => Ok(()),
                // Nothing is left to fetch: the server answers 416, which curl before 8 reports as an error. The caller checks the hash.
                Some(CURL_HTTP_ERROR) if max_size > 0 && std::fs::metadata(dest).is_ok_and(|m| m.len() == max_size) => Ok(()),
                Some(63) => Err(too_large()),
                // A release asset that was never uploaded (or a wrong name in the list): GitHub answers 404.
                Some(CURL_HTTP_ERROR) => Err("The update file isn't on the server. Nothing was installed.".into()),
                Some(CURL_PROTOCOL) => Err(NOT_HTTPS.into()),
                Some(28) => Err("The download server stopped responding. Nothing was installed. Try again.".into()),
                Some(CURL_WRITE_ERROR) => Err(CARD_WRITE.into()),
                #[cfg(feature = "brick")]
                _ if !proxy_args(url, Some("x")).is_empty() => Err("Couldn't reach the update server over Tailscale. Is Tailscale on and connected?".into()),
                code => Err(clock_reason(code, clock_wrong()).or_else(|| no_wifi_here("Download failed. Check Wi-Fi.")).unwrap_or("Download failed. Check Wi-Fi.").into()),
            };
        }
        let len = std::fs::metadata(dest).map_or(0, |m| m.len());
        progress(len);
        if len > high_water {
            high_water = len;
            grew_at = Instant::now();
            cancel.set_phase(WorkerPhase::Downloading);
        }
        if cancel.is_cancelled() {
            let _ = child.kill();
            let _ = child.wait();
            return Err("Download cancelled.".into());
        }
        // Nothing new for a while: the server or the line is gone. Still coming, but too slowly for this file: say so.
        if grew_at.elapsed() >= tools.no_progress || started.elapsed() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            if grew_at.elapsed() < tools.no_progress {
                return Err(TOO_SLOW.into());
            }
            return Err("The download server stopped responding. Nothing was installed. Try again.".into());
        }
        // A server that doesn't announce its size is caught here instead of by curl.
        if max_size > 0 && len > max_size {
            let _ = child.kill();
            let _ = child.wait();
            let _ = std::fs::remove_file(dest);
            return Err(too_large());
        }
        let poll = if started.elapsed() < Duration::from_millis(200) {
            Duration::from_millis(5)
        } else {
            Duration::from_millis(100)
        };
        std::thread::sleep(poll);
    }
}

/// [`download`] through a [`Bridge`] (Android): it runs on its own thread while this one reports the bytes so far and,
/// on B, puts down the stop file the bridge looks for. The same messages as curl's way.
fn bridged(bridge: Bridge, url: &str, dest: &Path, size: u64, cancel: &Cancel, progress: &dyn Fn(u64)) -> Result<(), String> {
    const FAILED: &str = "Download failed. Check Wi-Fi.";
    if size == 0 {
        return Err(FAILED.into());
    }
    let mut name = dest.file_name().unwrap_or_default().to_os_string();
    name.push(".stop");
    let stop = dest.with_file_name(name);
    let _ = std::fs::remove_file(&stop);
    let len = || std::fs::metadata(dest).map_or(0, |m| m.len());
    let result = std::thread::scope(|s| {
        let job = s.spawn(|| bridge(url, dest, size, &stop));
        let mut high_water = len();
        while !job.is_finished() {
            let now = len();
            progress(now);
            if now > high_water {
                high_water = now;
                cancel.set_phase(WorkerPhase::Downloading);
            }
            if cancel.is_cancelled() && !stop.exists() {
                let _ = std::fs::File::create(&stop);
            }
            std::thread::sleep(Duration::from_millis(50));
        }
        job.join().unwrap_or_else(|_| Err(FAILED.into()))
    });
    let _ = std::fs::remove_file(&stop);
    progress(len());
    if cancel.is_cancelled() {
        return Err("Download cancelled.".into());
    }
    if len() > size {
        let _ = std::fs::remove_file(dest);
        return Err("The download is larger than announced. Nothing was installed.".into());
    }
    result.map_err(|e| {
        eprintln!("download: {url}: {e}");
        FAILED.to_string()
    })
}

/// Downloads `rel` to `dest` and checks size and SHA-256 against the signed list.
fn download_checked(tools: &Tools, rel: &Release, manifest_url: &str, dest: &Path, cancel: &Cancel, progress: &dyn Fn(u64)) -> Result<(), String> {
    cancel.begin_file(rel.size);
    let report = |n| { cancel.bytes(n); progress(n); };
    let result = download_checked_reporting(tools, rel, manifest_url, dest, cancel, &report);
    if result.is_ok() { cancel.file_done(); }
    result
}

fn download_checked_reporting(tools: &Tools, rel: &Release, manifest_url: &str, dest: &Path, cancel: &Cancel, progress: &dyn Fn(u64)) -> Result<(), String> {
    // An install from the update file on the card takes the file from there, checked the same way (`card`).
    if let Some(result) = card::from_bundle(rel, dest, cancel, progress) {
        return result;
    }
    // Validate every signed address before starting anything; never downgrade transport on fallback.
    let urls = rel.download_urls(manifest_url);
    if urls.len() > 4 {
        return Err("The update list names too many download servers. Nothing was installed.".into());
    }
    if urls.iter().any(|u| !scheme_allowed(tools.protocols, u)) {
        return Err("The update list names a file that isn't on https. Nothing was installed.".into());
    }
    if dest.exists() && std::fs::metadata(dest).map_or(0, |m| m.len()) > rel.size {
        std::fs::remove_file(dest).map_err(|e| e.to_string())?;
    }
    let mut last = String::new();
    for (i, url) in urls.iter().enumerate() {
        if cancel.is_cancelled() {
            return Err("Download cancelled.".into());
        }
        if i > 0 {
            // A failed source may have supplied wrong bytes. Never resume those on another host.
            if dest.exists() {
                std::fs::remove_file(dest).map_err(|e| e.to_string())?;
            }
            progress(0);
        }
        if i > 0 { cancel.retrying(i as u32 + 1, urls.len() as u32); }
        cancel.set_phase(if i == 0 { WorkerPhase::Connecting } else { WorkerPhase::Fallback });
        let attempt = || {
            download(tools, url, dest, rel.size, cancel, progress).and_then(|()| {
                cancel.set_phase(WorkerPhase::CheckingDownload);
                let size = std::fs::metadata(dest).map_or(0, |m| m.len());
                let hash = store::sha256_file(dest).map_err(|e| e.to_string())?;
                if size != rel.size || hash != rel.sha256.to_lowercase() {
                    let _ = std::fs::remove_file(dest);
                    return Err(DAMAGED.to_string());
                }
                Ok(())
            })
        };
        // A part kept from an earlier try (a lost line, a power cut, which on a FAT card can leave junk at its end) is
        // continued; when the whole then doesn't match, the part was bad, not the server: once more from nothing (the check
        // removed it), before the next server.
        let resumed = std::fs::metadata(dest).is_ok_and(|m| m.len() > 0);
        let result = match attempt() {
            Err(e) if resumed && e == DAMAGED && !cancel.is_cancelled() => {
                progress(0);
                cancel.set_phase(if i == 0 { WorkerPhase::Connecting } else { WorkerPhase::Fallback });
                attempt()
            }
            other => other,
        };
        match result {
            Ok(()) => {
                cancel.set_phase(WorkerPhase::Preparing);
                return Ok(());
            }
            Err(e) => {
                if cancel.is_cancelled() {
                    return Err("Download cancelled.".into());
                }
                eprintln!("update: source {}/{} failed: {e}", i + 1, urls.len());
                last = e;
            }
        }
    }
    Err(last)
}

/// Entries of a tar, refused if any would land outside the target directory.
fn tar_entries(tar: &Path) -> Result<Vec<String>, String> {
    let out = Command::new("tar").arg("-tf").arg(tar).output().map_err(|e| e.to_string())?;
    if !out.status.success() {
        return Err("The update file can't be read.".into());
    }
    let names: Vec<String> = String::from_utf8_lossy(&out.stdout).lines().map(|l| l.trim_start_matches("./").to_string()).collect();
    if names.iter().any(|n| n.starts_with('/') || n.split('/').any(|c| c == "..")) {
        return Err("The update contains unsafe paths. Nothing was installed.".into());
    }
    Ok(names)
}

// ---------------------------------------------------------------------------------------------
// App

fn link(target: &str, at: &Path) -> std::io::Result<()> {
    // A new link under a temporary name, renamed over the old one: never a moment without it.
    let tmp = at.with_extension("new-link");
    let _ = std::fs::remove_file(&tmp);
    std::os::unix::fs::symlink(target, &tmp)?;
    std::fs::rename(&tmp, at)
}

fn link_target(at: &Path) -> Option<String> {
    std::fs::read_link(at).ok().map(|p| p.to_string_lossy().into_owned())
}

/// Files a release carries and that are linked from the root.
const APP_FILES: [&str; 3] = ["pocket-ui", "pocket-core", "portmaster-setup.sh"];

/// Never overwrite a folder that current, previous or known-good may still name.
/// A retry/rebuilt package can have the same version as an existing release.
fn unused_release(root: &Path, version: &str) -> String {
    let base = format!("releases/{version}");
    let mut dir = base.clone();
    let mut n = 0;
    while std::fs::symlink_metadata(root.join(&dir)).is_ok() {
        n += 1;
        dir = format!("{base}-install-{n}");
    }
    dir
}

/// Copies a flat install (copied files, as dev.sh used to deploy) into releases/<version>-local
/// so that it can become `previous`.
pub fn ensure_layout(root: &Path) -> Result<(), String> {
    if root.join("current").exists() {
        return Ok(());
    }
    let dir = unused_release(root, &format!("{}-local", app_version()));
    std::fs::create_dir_all(root.join(&dir)).map_err(|e| e.to_string())?;
    for f in APP_FILES {
        let flat = root.join(f);
        if flat.is_file() && !flat.is_symlink() {
            // Keep the flat boot path intact until each replacement link is ready.
            std::fs::copy(&flat, root.join(&dir).join(f)).map_err(|e| e.to_string())?;
            crash_point(&format!("layout-copied-{f}"));
        }
    }
    crate::fsutil::sync_tree(&root.join(&dir)).map_err(|e| e.to_string())?;
    crate::fsutil::sync_dir(&root.join("releases"));
    crash_point("layout-synced");
    link(&dir, &root.join("current")).map_err(|e| e.to_string())?;
    crate::fsutil::sync_dir(root);
    crash_point("layout-current");
    link_files(root)
}

fn link_files(root: &Path) -> Result<(), String> {
    for f in APP_FILES {
        let at = root.join(f);
        if link_target(&at).as_deref() != Some(&format!("current/{f}")) {
            link(&format!("current/{f}"), &at).map_err(|e| e.to_string())?;
            crash_point(&format!("layout-linked-{f}"));
        }
    }
    Ok(())
}

/// Downloads, checks and switches to `rel`. The caller restarts pocket-ui afterwards.
pub fn install_app(rel: &Release, manifest_url: &str, root: &Path, cancel: &Cancel, progress: &dyn Fn(u64)) -> Result<(), String> {
    install_app_with_hakux(rel, None, manifest_url, root, cancel, progress)
}

/// Like [`install_app`], also installing the optional signed `hakux` Xbox core package on devices
/// where [`crate::hakux::supported`] is true and the installed core is missing, damaged or older.
/// Non-Xbox devices never download or unpack `hakux`.
pub fn install_app_with_hakux(
    rel: &Release,
    hakux: Option<&Release>,
    manifest_url: &str,
    root: &Path,
    cancel: &Cancel,
    progress: &dyn Fn(u64),
) -> Result<(), String> {
    install_app_with_hakux_for(rel, hakux, manifest_url, root, crate::device::current(), cancel, progress)
}

#[cfg(target_os = "linux")]
fn unpack_and_verify_hakux(
    tarball: &Path,
    staging: &Path,
    cancel: &Cancel,
) -> Result<(), String> {
    let _ = std::fs::remove_dir_all(staging);
    let unpacked = std::fs::read(tarball).map_err(|e| e.to_string()).and_then(|data| {
        crate::untar::unpack_reporting(&data, staging, &|done, total| {
            if done == 0 { cancel.work_begin(total); } else { cancel.work_at(done); }
        })
    });
    let _ = std::fs::remove_file(tarball);
    let names = unpacked?;
    let source = staging.join("hakux");
    for required in ["hakux/hakux_libretro.so", "hakux/hakux_libretro.info", "hakux/SHA256SUMS"] {
        if !names.iter().any(|n| n.path == required && !n.dir) {
            let _ = std::fs::remove_dir_all(staging);
            return Err(format!("The update is missing {required}. Nothing was installed."));
        }
    }
    if let Err(e) = crate::hakux::verify_bundle(&source) {
        let _ = std::fs::remove_dir_all(staging);
        return Err(format!("Couldn't write the update to the SD card ({e}). Nothing was changed."));
    }
    Ok(())
}

fn install_app_with_hakux_for(
    rel: &Release,
    hakux: Option<&Release>,
    manifest_url: &str,
    root: &Path,
    device: &crate::device::Device,
    cancel: &Cancel,
    progress: &dyn Fn(u64),
) -> Result<(), String> {
    cancel.boundary(CancelBoundary::Download);
    cancel.set_phase(WorkerPhase::Layout);

    // Decide hakuX need up front (before downloading or modifying anything):
    // - Non-Xbox devices never download or unpack it.
    // - Xbox-capable devices fail closed if the signed manifest omits `hakux` while no verified live core exists.
    #[cfg(target_os = "linux")]
    let want_hakux = if crate::hakux::supported(device) {
        match hakux {
            Some(h) if crate::hakux::needs_update(root, &h.version) => Some(h),
            Some(_) => None,
            None if crate::hakux::needs_update(root, "") => {
                return Err("The update is missing hakux/hakux_libretro.so. Nothing was installed.".into());
            }
            None => None,
        }
    } else {
        None
    };
    #[cfg(not(target_os = "linux"))]
    let want_hakux: Option<&Release> = {
        let _ = (hakux, device);
        None
    };

    ensure_layout(root)?;
    let releases = root.join("releases");
    clear_leftovers(&releases, &rel.version);
    let tarball = releases.join(format!(".download-{}.tar.gz", rel.version));
    let have_app = std::fs::metadata(&tarball).map_or(0, |m| m.len()).min(rel.size);
    let hakux_tarball = want_hakux.map(|h| releases.join(format!(".download-hakux-{}.tar.gz", h.version)));
    let have_hakux = want_hakux.zip(hakux_tarball.as_ref()).map_or(0, |(h, p)| std::fs::metadata(p).map_or(0, |m| m.len()).min(h.size));
    let total_download = rel.size.saturating_add(want_hakux.map_or(0, |h| h.size));
    room_for_app(total_download, have_app.saturating_add(have_hakux), crate::starter::free_bytes(&releases))?;

    // Plan the full download (app + optional hakuX companion) up front so the progress bar moves smoothly
    // to 100 % and both downloads complete inside the single cancellable download phase.
    if want_hakux.is_some() {
        cancel.files_known(total_download);
    }
    download_checked(&TOOLS, rel, manifest_url, &tarball, cancel, progress)?;
    if let (Some(h), Some(ht)) = (want_hakux, hakux_tarball.as_ref()) {
        download_checked(&TOOLS, h, manifest_url, ht, cancel, progress)?;
    }
    crash_point("downloaded");
    cancel.set_phase(WorkerPhase::Unpacking);

    // Only plain files and folders, no setuid bits (B4); see untar.rs.
    let staging = releases.join(format!(".staging-{}", rel.version));
    let _ = std::fs::remove_dir_all(&staging);
    // Step 2 on the page: the bytes handed to tar.
    let unpacked = std::fs::read(&tarball).map_err(|e| e.to_string()).and_then(|data| crate::untar::unpack_reporting(&data, &staging, &|done, total| {
        if done == 0 { cancel.work_begin(total); } else { cancel.work_at(done); }
    }));
    crash_point("unpacked");
    let _ = std::fs::remove_file(&tarball);
    let names = unpacked?;
    let hakux_staging = want_hakux.map(|h| releases.join(format!(".staging-hakux-{}", h.version)));
    let cleanup_all = |app_s: &Path, hk_s: Option<&PathBuf>, hk_t: Option<&PathBuf>| {
        let _ = std::fs::remove_dir_all(app_s);
        if let Some(p) = hk_s { let _ = std::fs::remove_dir_all(p); }
        if let Some(p) = hk_t { let _ = std::fs::remove_file(p); }
    };
    cancel.set_phase(WorkerPhase::Validating);
    for required in ["pocket-ui", "pocket-core"] {
        if !names.iter().any(|n| n.path == required && !n.dir) {
            cleanup_all(&staging, hakux_staging.as_ref(), hakux_tarball.as_ref());
            return Err(format!("The update is missing {required}. Nothing was installed."));
        }
    }
    // Both programs have to run on this device and report the promised version.
    for bin in ["pocket-ui", "pocket-core"] {
        let out = Command::new(staging.join(bin)).arg("--version").output();
        let ok = out.as_ref().is_ok_and(|o| o.status.success() && reports_version(&String::from_utf8_lossy(&o.stdout), bin, &rel.version));
        if !ok {
            cleanup_all(&staging, hakux_staging.as_ref(), hakux_tarball.as_ref());
            return Err(format!("The new {bin} doesn't start on this device. Nothing was changed."));
        }
    }
    #[cfg(target_os = "linux")]
    if let (Some(ht), Some(hs)) = (hakux_tarball.as_ref(), hakux_staging.as_ref()) {
        if let Err(e) = unpack_and_verify_hakux(ht, hs, cancel) {
            cleanup_all(&staging, Some(hs), Some(ht));
            return Err(e);
        }
    }

    cancel.set_phase(WorkerPhase::Flushing);
    // Step 3 on the page: the files made durable.
    let mut flush_files = crate::fsutil::count_files(&staging);
    if let Some(hs) = hakux_staging.as_ref() {
        flush_files = flush_files.saturating_add(crate::fsutil::count_files(hs));
    }
    cancel.work_begin(flush_files);
    // The programs on the card before anything points at them: a power cut right after the switch must find them whole.
    if let Err(e) = crate::fsutil::sync_tree_with(&staging, &mut || cancel.work_add(1)) {
        cleanup_all(&staging, hakux_staging.as_ref(), None);
        return Err(format!("Couldn't write the update to the SD card ({e}). Nothing was changed."));
    }
    if let Some(hs) = hakux_staging.as_ref() {
        if let Err(e) = crate::fsutil::sync_tree_with(hs, &mut || cancel.work_add(1)) {
            cleanup_all(&staging, Some(hs), None);
            return Err(format!("Couldn't write the update to the SD card ({e}). Nothing was changed."));
        }
    }
    crash_point("synced");
    cancel.set_phase(WorkerPhase::Activating);
    let dir = unused_release(root, &rel.version);
    std::fs::rename(&staging, root.join(&dir)).map_err(|e| {
        if let Some(hs) = hakux_staging.as_ref() { let _ = std::fs::remove_dir_all(hs); }
        e.to_string()
    })?;
    crate::fsutil::sync_dir(&releases);
    crash_point("renamed");
    if let Some(old) = link_target(&root.join("current")).filter(|old| *old != dir) {
        link(&old, &root.join("previous")).map_err(|e| {
            if let Some(hs) = hakux_staging.as_ref() { let _ = std::fs::remove_dir_all(hs); }
            e.to_string()
        })?;
    }
    crash_point("previous");
    // Atomically exchange the verified shared hakuX core before writing `update-pending` and moving
    // `current`: a seeding error leaves neither `update-pending` nor `current` changed. Because the
    // shared core lives beside releases, a later `current` link failure or rollback keeps the verified
    // core (backward-compatible across app versions).
    #[cfg(target_os = "linux")]
    if let Some(hs) = hakux_staging.as_ref() {
        let res = crate::hakux::seed_bundle_checked(&hs.join("hakux"), root, true)
            .map_err(|e| format!("Couldn't write the update to the SD card ({e}). Nothing was changed."));
        let _ = std::fs::remove_dir_all(hs);
        res?;
    }
    // Synced with its folder, so `previous` is on the card too before `current` moves.
    crate::fsutil::write_atomic(&root.join("update-pending"), rel.version.as_bytes()).map_err(|e| e.to_string())?;
    crash_point("pending");
    link(&dir, &root.join("current")).map_err(|e| e.to_string())?;
    crash_point("current");
    link_files(root)?;
    crate::fsutil::sync_dir(root);
    crash_point("linked");
    cancel.set_phase(WorkerPhase::Pruning);
    prune(root);
    Ok(())
}

/// Tests (`crash_tests`): the install ends here the way a power cut or `kill -9` ends it, when POCKETUI_TEST_CRASH_AT
/// names `step`.
#[cfg(test)]
fn crash_point(step: &str) {
    if std::env::var("POCKETUI_TEST_CRASH_AT").is_ok_and(|s| s == step) {
        // SAFETY: kill(2) on this process: SIGKILL ends it at once, nothing of it runs afterwards.
        unsafe { libc::kill(libc::getpid(), libc::SIGKILL) };
    }
}

#[cfg(not(test))]
fn crash_point(_: &str) {}

/// What `<bin> --version` has to print: exactly `<bin> <version>`. A substring test would take
/// "pocket-ui 11.2.3" for 1.2.3.
fn reports_version(stdout: &str, bin: &str, version: &str) -> bool {
    stdout.trim() == format!("{bin} {version}")
}

// ---------------------------------------------------------------------------------------------
// App on the TrimUI Brick's own card (docs/TRIMUI-BRICK-REMOTE.md)

/// The Brick card's public channel: the signed list on the website, the program folder's tarball on the GitHub release it names
/// (docs/UPDATE-CHANNEL.md, "The Brick card"). A card is never offered the ROCKNIX tarball, which `install_brick` would refuse anyway.
#[cfg(feature = "brick")]
pub const BRICK_DEFAULT_URL: &str = "https://pocketui.xyz/updates/brick/update.json";

/// The channel this build was given: in a `--features brick` build POCKETUI_UPDATE_URL (the Brick card's start script reads it from
/// `app/update-url`; only a private development card has one), else the Brick's public channel on its own card and the ROCKNIX one
/// everywhere else. settings.json `update_url` still wins over all of them.
#[cfg(feature = "brick")]
pub fn default_url() -> String {
    if crate::paperplane::host() { return String::new(); }
    if crate::darkos::host() {
        return darkos_url_from(std::env::var("POCKETUI_DARKOS_UPDATE_URL").ok());
    }
    if crate::baseos::host() {
        return baseos_url_from(std::env::var("POCKETUI_BASEOS_UPDATE_URL").ok());
    }
    default_url_from(std::env::var("POCKETUI_UPDATE_URL").ok(), brick_card().is_some())
}

/// The dArkOS port's channel: the releases' list (`updates/darkos/`), or what the port folder's `update-url` names (start.sh passes it as
/// POCKETUI_DARKOS_UPDATE_URL): a beta zip carries the beta channel there (`updates/darkos-test/`, docs/DARKOS.md "Channels").
#[cfg(feature = "brick")]
pub const DARKOS_DEFAULT_URL: &str = "https://pocketui.xyz/updates/darkos/update.json";

#[cfg(feature = "brick")]
fn darkos_url_from(given: Option<String>) -> String {
    given.map(|u| u.trim().to_string()).filter(|u| !u.is_empty()).unwrap_or_else(|| DARKOS_DEFAULT_URL.to_string())
}

/// pocket-ui on BaseOS (H700): its own signed list (`updates/baseos/`), whose beta twin is `beta-feeds/baseos-update.json`
/// (`beta_url_for`). A private test card names another list in `pocket-ui/update-url` (start.sh passes it as
/// POCKETUI_BASEOS_UPDATE_URL). Never the Brick's list: its program folder would not start on BaseOS.
#[cfg(feature = "brick")]
pub const BASEOS_DEFAULT_URL: &str = crate::update_channel::STABLE_URL_BASEOS;
/// The `target` a BaseOS update list must name (`baseos_manifest`).
#[cfg(feature = "brick")]
pub const BASEOS_TARGET: &str = "baseos-h700";

#[cfg(feature = "brick")]
fn baseos_url_from(given: Option<String>) -> String {
    given.map(|u| u.trim().to_string()).filter(|u| !u.is_empty()).unwrap_or_else(|| BASEOS_DEFAULT_URL.to_string())
}

#[cfg(feature = "brick")]
fn default_url_from(given: Option<String>, on_card: bool) -> String {
    match given.as_deref().map(str::trim).filter(|u| !u.is_empty()) {
        Some(u) => u.to_string(),
        None if on_card => BRICK_DEFAULT_URL.to_string(),
        None => DEFAULT_URL.to_string(),
    }
}

/// The card's pocket-ui folder when this is the Brick's own card (POCKETUI_BRICK_CARD, set by its start script; read only by a
/// `--features brick` build): an update replaces the program folder there instead of `APP_ROOT`'s releases.
#[cfg(feature = "brick")]
pub fn brick_card() -> Option<PathBuf> {
    std::env::var_os("POCKETUI_BRICK_CARD").filter(|v| !v.is_empty()).map(PathBuf::from)
}

/// Installs the app: into the Brick card's folder there (`install_brick`), else as a release under `APP_ROOT` (`install_app`).
#[cfg(feature = "brick")]
pub fn install(rel: &Release, manifest_url: &str, cancel: &Cancel, progress: &dyn Fn(u64)) -> Result<(), String> {
    if crate::paperplane::host() { return Err(DISABLED.into()); }
    match brick_card() {
        Some(card) if crate::darkos::host() => brick::install_darkos(rel, manifest_url, &card, cancel, progress),
        Some(card) if crate::baseos::host() => brick::install_baseos(rel, manifest_url, &card, cancel, progress),
        Some(card) => install_brick(rel, manifest_url, &card, cancel, progress),
        None => install_app(rel, manifest_url, Path::new(APP_ROOT), cancel, progress),
    }
}

#[cfg(feature = "brick")]
mod brick;
#[cfg(feature = "brick")]
mod brick_assets;
#[cfg(feature = "brick")]
mod brick_delta;
#[cfg(feature = "brick")]
pub(crate) mod brick_io;
#[cfg(feature = "brick")]
mod brick_seed;
/// Install only changed bundled engine data before the Brick UI starts; unchanged BIOS files are never rewritten.
#[cfg(feature = "brick")]
pub fn seed_brick_data(source: &Path, destination: &Path) -> std::io::Result<()> {
    brick_seed::seed(source, destination)
}
/// Seed engine data and publish its release marker only after every file is durable.
#[cfg(feature = "brick")]
pub fn seed_brick_data_for_release(source: &Path, destination: &Path, release: &str) -> std::io::Result<()> {
    brick_seed::seed_release(source, destination, release)
}
#[cfg(feature = "brick")]
pub use brick::install_brick;

/// Removes releases other than current, previous and known-good.
/// Hidden work files of an install that never finished (power loss, a version that was never retried):
/// `prune` leaves hidden entries alone, so they would stay for good. The download of `version` stays so
/// it can resume; a half unpacked folder is never reused.
fn clear_leftovers(releases: &Path, version: &str) {
    let resume = format!(".download-{version}.tar.gz");
    let Ok(entries) = std::fs::read_dir(releases) else { return };
    for e in entries.flatten() {
        let name = e.file_name().to_string_lossy().into_owned();
        if (name.starts_with(".download-") || name.starts_with(".staging-")) && name != resume {
            let _ = if e.path().is_dir() { std::fs::remove_dir_all(e.path()) } else { std::fs::remove_file(e.path()) };
        }
    }
}

fn prune(root: &Path) {
    let keep: Vec<String> = ["current", "previous", "known-good"].iter().filter_map(|l| link_target(&root.join(l))).collect();
    let Ok(entries) = std::fs::read_dir(root.join("releases")) else { return };
    for e in entries.flatten() {
        let rel = format!("releases/{}", e.file_name().to_string_lossy());
        if !keep.contains(&rel) && !e.file_name().to_string_lossy().starts_with('.') {
            let _ = std::fs::remove_dir_all(e.path());
        }
    }
}

/// Called once this version has run long enough: the update is kept. Only the version the update
/// installed may confirm it; the old process that installed it is still running for a moment.
pub fn confirm_running(root: &Path) {
    if pending_is_ours(root) {
        let _ = std::fs::remove_file(root.join("update-pending"));
    }
}

/// True while update-pending names the version that is running now.
fn pending_is_ours(root: &Path) -> bool {
    std::fs::read_to_string(root.join("update-pending")).is_ok_and(|v| v.trim() == app_version())
}

static FRAME_PRESENTED: AtomicBool = AtomicBool::new(false);

/// The UI calls this once the start has settled: a picture was shown and the work after it ran (`startup::StartWork`).
pub fn mark_frame_presented() {
    FRAME_PRESENTED.store(true, Ordering::SeqCst);
}

pub fn frame_presented() -> bool {
    FRAME_PRESENTED.load(Ordering::SeqCst)
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Verdict {
    Wait,
    Confirm,
    GiveUp,
}

/// What to do about a just-installed version, given whether it has presented a frame and how
/// long the process has been running.
pub fn health_verdict(presented: bool, elapsed: Duration, watchdog: Duration) -> Verdict {
    if presented {
        Verdict::Confirm
    } else if elapsed >= watchdog {
        Verdict::GiveUp
    } else {
        Verdict::Wait
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Health {
    /// update-pending doesn't name this version: nothing to confirm, nothing to watch.
    NotPending,
    /// A picture was shown and the start's work is done; update-pending is gone and the launcher keeps this version.
    Confirmed,
    /// No frame within the watchdog time; update-pending is still there for the launcher.
    TimedOut,
    /// A frame, but the player next to this pocket-ui doesn't run (`release_settled`); update-pending stays, as for
    /// `TimedOut`.
    Broken,
}

/// Before a just-installed version confirms itself: its folder `release` (where the running pocket-ui is) on the card,
/// and its pocket-core starts and is the same version. The pocket-ui that installed it may be an older one that never
/// synced (up to 0.2.x): until now a power cut could still leave empty programs behind a confirmed version. Err says why
/// not; update-pending then stays and the launcher takes the previous version back.
pub fn release_settled(release: &Path) -> Result<(), String> {
    let _ = crate::fsutil::sync_tree(release);
    let core = release.join("pocket-core");
    let out = Command::new(&core).arg("--version").output();
    if out.as_ref().is_ok_and(|o| o.status.success() && reports_version(&String::from_utf8_lossy(&o.stdout), "pocket-core", app_version())) {
        Ok(())
    } else {
        Err(format!("{} doesn't start as pocket-core {}", core.display(), app_version()))
    }
}

/// Runs on its own thread from the start of the process (`started`). Returns once update-pending
/// is gone because the first frame appeared (`Confirmed`), or when `watchdog` has passed without
/// one (`TimedOut`: the caller exits with `WATCHDOG_EXIT` and update-pending stays for the launcher). `release`: the
/// folder of the running programs, checked before the update is kept (`release_settled`, else `Broken`).
pub fn watch_health(root: &Path, release: &Path, started: Instant, presented: &dyn Fn() -> bool, poll: Duration, watchdog: Duration) -> Health {
    if !pending_is_ours(root) {
        return Health::NotPending;
    }
    loop {
        match health_verdict(presented(), started.elapsed(), watchdog) {
            Verdict::Confirm => {
                if let Err(why) = release_settled(release) {
                    eprintln!("update: {why}");
                    return Health::Broken;
                }
                confirm_running(root);
                if root == Path::new(APP_ROOT) && !cfg!(feature = "brick") && std::env::var_os("POCKETUI_MOCK").is_none()
                    && !pending_is_ours(root)
                {
                    image_files::refresh(root, Path::new("/flash"), |act| crate::fsutil::with_writable_flash(act));
                }
                return Health::Confirmed;
            }
            Verdict::GiveUp => return Health::TimedOut,
            Verdict::Wait => std::thread::sleep(poll),
        }
    }
}

/// Whether an update that has been running since `busy_since` still keeps auto-sleep off.
pub fn busy_blocks_sleep(busy_since: Option<Instant>, now: Instant) -> bool {
    busy_since.is_some_and(|since| now.saturating_duration_since(since) < BUSY_BLOCKS_SLEEP_FOR)
}

/// The version the launcher gave up on and switched away from, reported once.
pub fn take_rollback_note(root: &Path) -> Option<String> {
    let path = root.join("rolled-back");
    let note = std::fs::read_to_string(&path).ok()?;
    let _ = std::fs::remove_file(path);
    Some(note.trim().to_string())
}

// ---------------------------------------------------------------------------------------------
// OS

/// A field of an os-release file.
pub fn os_release_field(text: &str, key: &str) -> Option<String> {
    text.lines().find_map(|l| l.strip_prefix(key)?.strip_prefix('=').map(|v| v.trim().trim_matches('"').to_string()))
}

pub fn os_version() -> Option<String> {
    os_release_field(&std::fs::read_to_string("/etc/os-release").ok()?, "OS_VERSION")
}

/// On our SD image only: the system's name and version (`NAME=`, `VERSION=`), written by scripts/make-image.sh from
/// scripts/image/pins.sh POCKET_OS_NAME. A ROCKNIX card with pocket-ui added has no such file.
pub const OS_BRAND_FILE: &str = "/flash/pocket-ui-info/pocket-ui-os.txt";

/// Settings > About's System row. On our SD image "pocket-ui OS 0.1.7 · built on ROCKNIX 20261001 (SM8250)": the
/// image's name and version, and the ROCKNIX underneath as /etc/os-release says (so it stays true after an OS update).
/// On a ROCKNIX card with pocket-ui added "ROCKNIX 20261001 (SM8250)". None (no row) where os-release has no OS_NAME
pub fn os_brand_line(os_release: &str, brand: Option<&str>) -> Option<String> {
    let field = |k: &str| os_release_field(os_release, k).filter(|v| !v.is_empty());
    let base = field("OS_NAME").map(|name| {
        let mut base = field("OS_VERSION").map_or(name.clone(), |v| format!("{name} {v}"));
        if let Some(device) = field("HW_DEVICE") {
            base = format!("{base} ({device})");
        }
        base
    });
    let ours = brand.and_then(|b| {
        let name = os_release_field(b, "NAME").filter(|v| !v.is_empty())?;
        Some(os_release_field(b, "VERSION").filter(|v| !v.is_empty()).map_or(name.clone(), |v| format!("{name} {v}")))
    });
    match (ours, base) {
        (Some(ours), Some(base)) => Some(format!("{ours} · built on {base}")),
        (ours, base) => ours.or(base),
    }
}

/// `os_brand_line` for this device, read once (two small files) and kept: the About page's frames only look here.
pub fn os_brand() -> Option<&'static str> {
    static LINE: std::sync::OnceLock<Option<String>> = std::sync::OnceLock::new();
    LINE.get_or_init(|| {
        if let Some(version) = system::running_version() { return Some(format!("BaseOS {version}")); }
        let os_release = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
        os_brand_line(&os_release, read_small(Path::new(OS_BRAND_FILE), 4096).as_deref())
    })
    .as_deref()
}

/// ROCKNIX started from a computer with `fastboot boot` (our test image adds `nodtbo`, see
/// docs/FASTBOOT-TEST.md). Its kernel comes from that image, not from the SD card, so after an OS
/// update the image has to be rebuilt from the new KERNEL.
pub fn booted_from_ram() -> bool {
    std::fs::read_to_string("/proc/cmdline").is_ok_and(|c| cmdline_has_nodtbo(&c))
}

fn cmdline_has_nodtbo(cmdline: &str) -> bool {
    cmdline.split_whitespace().any(|a| a == "nodtbo")
}

/// Words that have no business in an update script that only copies files to the SD card.
const BOOTLOADER_MARKERS: [&str; 12] =
    ["updateabl", "abl_", "/dev/block", "/dev/mmcblk", "/dev/sd", "/dev/ufs", "ufshc", "partlabel", "by-name", "fastboot", "flash_image", "dd "];

/// Recognize direct removal of the SD boot directories in the known update hooks.
fn removes_sd_boot_files(code: &str) -> bool {
    code.split(['\n', ';', '&', '|']).any(|command| {
        let mut words = command.split_whitespace().take_while(|word| !word.starts_with('#'));
        let name = words.find(|word| !matches!(*word, "if" | "then" | "else" | "do" | "command" | "busybox" | "/usr/bin/busybox" | "/bin/busybox"));
        matches!(name, Some("rm" | "/bin/rm" | "/usr/bin/rm" | "rmdir" | "/bin/rmdir" | "/usr/bin/rmdir"))
            && words.any(|word| {
                let path = word.replace(['\'', '"'], "");
                let relative = ["$boot_root/", "${boot_root}/", "/flash/"].iter().find_map(|root| path.strip_prefix(root));
                relative.is_some_and(|p| matches!(p.trim_end_matches('/'), "boot" | "efi" | "loader" | "boot/*" | "efi/*" | "loader/*" | "*"))
            })
    })
}

/// Refuses an OS update whose boot-time scripts could write a bootloader or remove SD boot directories.
/// `update_sh`/`canupdate_sh` are the new SYSTEM's usr/share/bootloader scripts, which the
/// initramfs runs while installing; `ships_updateabl` says whether usr/bin/updateabl exists in it.
pub fn bootloader_check(update_sh: Option<&str>, canupdate_sh: Option<&str>, ships_updateabl: bool) -> Result<(), String> {
    if ships_updateabl {
        return Err("This system update contains the tool that rewrites the internal bootloader. It was not installed.".into());
    }
    for script in [update_sh, canupdate_sh].into_iter().flatten() {
        let lower = script.to_lowercase();
        let code: String = lower.lines().filter(|l| !l.trim_start().starts_with('#')).collect::<Vec<_>>().join("\n");
        if removes_sd_boot_files(&code.replace("\\\n", "")) {
            return Err("This system update would remove the SD card's boot files. It was not installed.".into());
        }
        if let Some(m) = BOOTLOADER_MARKERS.iter().find(|m| code.contains(*m)) {
            return Err(format!("This system update would touch the bootloader or a partition (\"{}\"). It was not installed.", m.trim()));
        }
    }
    Ok(())
}

/// A text file of the new system, links followed.
fn read_text(sys: &dyn System, path: &str) -> Option<String> {
    let resolved = os_compat::resolve(sys, path)?;
    sys.read(&resolved).map(|b| String::from_utf8_lossy(&b).into_owned())
}

/// What the checks found in a new system that may be installed.
#[derive(Debug)]
pub struct OsCheck {
    /// Its OS_VERSION.
    pub version: String,
    /// Why its boot scripts may not run (`bootloader_check`).
    pub bootloader: Result<(), String>,
    pub report: os_compat::Report,
}

impl OsCheck {
    /// Why it may not be installed: the bootloader guard first, then what pocket-ui needs.
    pub fn refusal(&self) -> Option<String> {
        self.bootloader.clone().err().or_else(|| self.report.refusal())
    }
}

/// Checks a new system: the same device (`current`: this system's os-release; None skips that, for a dry run away
/// from ROCKNIX; Err with the message for the Updates page), nothing that writes bootloaders, and what pocket-ui
/// needs (`needs`). Both are looked at in full; `OsCheck::refusal` says whether it may be installed.
pub fn inspect_system(sys: &dyn System, current: Option<&str>, needs: &Needs) -> Result<OsCheck, String> {
    let os_release = read_text(sys, "etc/os-release")
        .or_else(|| read_text(sys, "usr/lib/os-release"))
        .ok_or("The new system has no version information. It was not installed.")?;
    if let Some(current) = current {
        for key in ["HW_DEVICE", "HW_ARCH"] {
            if os_release_field(&os_release, key) != os_release_field(current, key) {
                return Err("This system update is for a different device. It was not installed.".into());
            }
        }
    }
    let version = os_release_field(&os_release, "OS_VERSION").unwrap_or_default();
    let bootloader = bootloader_check(
        read_text(sys, "usr/share/bootloader/update.sh").as_deref(),
        read_text(sys, "usr/share/bootloader/canupdate.sh").as_deref(),
        sys.entry("usr/bin/updateabl").is_some(),
    );
    Ok(OsCheck { version, bootloader, report: os_compat::check(sys, needs) })
}

/// Opens the SYSTEM inside an update tar (unpacked into `work`, removed again) and checks it (`inspect_system`).
fn check_os_tar(tools: &Tools, tar: &Path, work: &Path, current: Option<&str>, needs: &Needs) -> Result<OsCheck, String> {
    let names = tar_entries(tar)?;
    let find = |file: &str| {
        names
            .iter()
            .find(|n| n.ends_with(&format!("/target/{file}")) && n.matches('/').count() == 2)
            .cloned()
    };
    let (Some(system), Some(_), Some(_), Some(_)) = (find("SYSTEM"), find("KERNEL"), find("SYSTEM.md5"), find("KERNEL.md5")) else {
        return Err("This is not a complete system update. It was not installed.".into());
    };
    let _ = std::fs::remove_dir_all(work);
    std::fs::create_dir_all(work).map_err(|e| e.to_string())?;
    let extracted = Command::new("tar")
        .arg("-xf")
        .arg(tar)
        .arg("-C")
        .arg(work)
        .arg(&system)
        .status()
        .is_ok_and(|s| s.success());
    let image = work.join(&system);
    let result = (|| {
        if !extracted {
            return Err("Couldn't unpack the system update.".to_string());
        }
        inspect_system(&os_compat::Squashfs::open(tools.unsquashfs, &image)?, current, needs)
    })();
    let _ = std::fs::remove_dir_all(work);
    result
}

/// `pocket-ui --check-os-update <path>`: the checks of `stage_os` on an update tar, a SYSTEM squashfs or an unpacked
/// system folder, printed in full, without staging anything. Exit code 0: it would be installed (maybe with notes),
/// 1: it would be refused, 2: no path given.
pub fn check_os_update_cli(path: Option<&str>) -> i32 {
    let Some(path) = path.map(Path::new) else {
        eprintln!("usage: pocket-ui --check-os-update <ROCKNIX-...tar | SYSTEM | unpacked system folder>");
        return 2;
    };
    let current = std::fs::read_to_string("/etc/os-release").ok().filter(|t| os_release_field(t, "HW_DEVICE").is_some());
    let needs = Needs::installed(Path::new(APP_ROOT));
    println!("Checking {} for pocket-ui {}", path.display(), app_version());
    if current.is_none() {
        println!("info   not on ROCKNIX: the device is not compared");
    }
    let result = if path.is_dir() {
        inspect_system(&os_compat::Dir(path.to_path_buf()), current.as_deref(), &needs)
    } else if path.extension().is_some_and(|e| e == "tar") {
        // The SYSTEM is unpacked on the card next to where stage_os unpacks it (it is over a gigabyte, /tmp is RAM).
        let work = if Path::new("/storage").is_dir() { Path::new(OS_STAGING).join("check-dry-run") } else { std::env::temp_dir().join(format!("pocket-ui-os-check-{}", std::process::id())) };
        check_os_tar(&TOOLS, path, &work, current.as_deref(), &needs)
    } else {
        os_compat::Squashfs::open(TOOLS.unsquashfs, path).and_then(|sys| inspect_system(&sys, current.as_deref(), &needs))
    };
    match result {
        Ok(c) => {
            print!("{}", c.report.text());
            if let Err(e) = &c.bootloader {
                println!("BLOCKS {e}");
            }
            if let Some(refusal) = c.refusal() {
                println!("REFUSED system {}: {refusal}", c.version);
                return 1;
            }
            println!("system {}: would be installed{}", c.version, if c.report.warnings().is_empty() { "" } else { ", with the notes above" });
            0
        }
        Err(e) => {
            println!("REFUSED {e}");
            1
        }
    }
}

/// Downloads and checks an OS release and places it where the initramfs installs it at the next
/// start. Nothing else on the device changes. Ok: the note for the Updates page when the new system lacks something
/// pocket-ui uses (`os_compat::Report::note`); the full report goes to the log either way.
pub fn stage_os(rel: &Release, manifest_url: &str, cancel: &Cancel, progress: &dyn Fn(u64)) -> Result<Option<String>, String> {
    let current = std::fs::read_to_string("/etc/os-release").unwrap_or_default();
    let needs = Needs::installed(Path::new(APP_ROOT));
    stage_os_in(&TOOLS, Path::new(OS_STAGING), Path::new(OS_UPDATE_DIR), &current, &needs, rel, manifest_url, cancel, progress)
}

#[allow(clippy::too_many_arguments)]
fn stage_os_in(
    tools: &Tools,
    staging: &Path,
    update_dir: &Path,
    current: &str,
    needs: &Needs,
    rel: &Release,
    manifest_url: &str,
    cancel: &Cancel,
    progress: &dyn Fn(u64),
) -> Result<Option<String>, String> {
    cancel.boundary(CancelBoundary::Download);
    let name = rel.url.rsplit('/').next().unwrap_or_default();
    if !name.ends_with(".tar") || name.contains("..") {
        return Err("The system update has an unexpected file name.".into());
    }
    let tar = staging.join(name);
    download_checked(tools, rel, manifest_url, &tar, cancel, progress)?;
    cancel.set_phase(WorkerPhase::Validating);
    let checked = check_os_tar(tools, &tar, &staging.join("check"), Some(current), needs).inspect_err(|e| {
        eprintln!("update: system {} refused: {e}", rel.version);
        let _ = std::fs::remove_file(&tar);
    })?;
    eprint!("update: system {} checked:\n{}", rel.version, checked.report.text());
    if let Some(refusal) = checked.refusal() {
        eprintln!("update: system {} refused: {refusal}", rel.version);
        let _ = std::fs::remove_file(&tar);
        return Err(refusal);
    }
    if checked.version != rel.version {
        let _ = std::fs::remove_file(&tar);
        return Err("The system update doesn't match its description. It was not installed.".into());
    }
    cancel.set_phase(WorkerPhase::StagingSystem);
    cancel_os_in(update_dir);
    std::fs::create_dir_all(update_dir).map_err(|e| e.to_string())?;
    // On our SD image the initramfs hook (deploy/image/mount-storage.sh) installs only a tar named here with the hash
    // it was checked with; anything else in .update (ES's updater, the Samba share) it moves aside. Written first, so
    // the tar is never there without it; a tar without it is refused, never installed.
    let approved = format!("{}  {name}\n", rel.sha256.to_lowercase());
    std::fs::write(update_dir.join(OS_APPROVAL), approved).map_err(|e| e.to_string())?;
    std::fs::rename(&tar, update_dir.join(name)).map_err(|e| e.to_string())?;
    Ok(checked.report.note())
}

/// The update waiting for the next start, if any.
pub fn staged_os() -> Option<PathBuf> {
    staged_os_in(Path::new(OS_UPDATE_DIR))
}

fn staged_os_in(dir: &Path) -> Option<PathBuf> {
    std::fs::read_dir(dir).ok()?.flatten().map(|e| e.path()).find(|p| p.extension().is_some_and(|e| e == "tar"))
}

/// Takes a waiting update back out.
pub fn cancel_os() {
    cancel_os_in(Path::new(OS_UPDATE_DIR));
}

fn cancel_os_in(dir: &Path) {
    while let Some(p) = staged_os_in(dir) {
        if std::fs::remove_file(&p).is_err() {
            break;
        }
    }
    let _ = std::fs::remove_file(dir.join(OS_APPROVAL));
}

/// Reads at most `limit` bytes of a small text file.
pub fn read_small(path: &Path, limit: u64) -> Option<String> {
    let mut s = String::new();
    std::fs::File::open(path).ok()?.take(limit).read_to_string(&mut s).ok()?;
    Some(s)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// R36S snapshots 2026-11-15: Updates said "Couldn't reach the update server. Check Wi-Fi." on a handheld without
    /// Wi-Fi. There it says so instead; with a chip, or online over a stick or cable, the usual words stay.
    #[test]
    fn a_handheld_without_wifi_is_not_told_to_check_wifi() {
        let generic = "Couldn't reach the update server. Check Wi-Fi.";
        assert_eq!(no_wifi_for(generic, false, false), Some(NO_WIFI_HERE));
        assert_eq!(no_wifi_for("Download failed. Check Wi-Fi.", false, false), Some(NO_WIFI_HERE));
        assert!(NO_WIFI_HERE.contains("update file") && NO_WIFI_HERE.contains("Look on the card"), "says what works instead");
        assert_eq!(no_wifi_for(generic, true, false), None, "a chip: check it");
        assert_eq!(no_wifi_for(generic, false, true), None, "online over a USB stick: the server is the problem");
        assert_eq!(no_wifi_for("Couldn't reach the update server over Tailscale. Is Tailscale on and connected?", false, false), None);
        for tsv in [include_str!("../assets/i18n/de.tsv"), include_str!("../assets/i18n/es.tsv"), include_str!("../assets/i18n/pt.tsv"),
                    include_str!("../assets/i18n/fr.tsv"), include_str!("../assets/i18n/it.tsv")] {
            assert!(tsv.lines().any(|l| l.split('\t').next() == Some(NO_WIFI_HERE)), "already translated");
        }
    }
    use crate::testutil::TestDir;
    use base64::Engine;
    use ed25519_dalek::{Signer, SigningKey};

    #[cfg(feature = "brick")]
    #[test]
    fn brick_numbered_builds_keep_their_identifiers_without_a_support_label() {
        assert!(newer("0.1.14-brick.6", "0.1.11-brick.202611032041"), "the first numbered build over the last date build");
        assert!(newer("0.1.14-brick.7", "0.1.14-brick.6") && !newer("0.1.14-brick.6", "0.1.14-brick.6"));
        assert!(newer("0.1.15-brick.1", "0.1.14-brick.9"), "a new release base starts at 1 again");
        assert!(newer("0.2.0-brick.7", "0.1.14-brick.6"), "update 7 on 0.2 over update 6 on 0.1.14");
        assert_eq!(brick_short("0.2.0-brick.7"), "0.2.0-brick.7");
        assert_eq!(brick_short("0.1.14-brick.6"), "0.1.14-brick.6");
        assert_eq!(brick_long("0.1.14-brick.6"), "0.1.14-brick.6 for TrimUI Brick");
        assert_eq!(brick_long("0.1.11-brick.202611032041"), "0.1.11-brick.202611032041", "a date build stays as it is");
        assert_eq!(brick_short("0.1.14"), "0.1.14");
        assert_eq!(brick_long("0.2.1"), "0.2.1 for TrimUI Brick", "a public release");
        assert!(newer("0.2.1", "0.2.0-brick.7") && newer("0.2.1-brick.8", "0.2.1"), "public over the numbered build before it, the next build over both");
    }

    /// About said "for TrimUI Brick" on an RG35XX Plus: only a TrimUI Brick, or a computer that names nothing, is one.
    #[cfg(all(feature = "brick", target_os = "linux"))]
    #[test]
    fn about_names_the_handheld_it_runs_on() {
        const NAMES: [(&str, Option<&str>); 3] =
            [("rg35xx-plus", Some("Anbernic RG35XX Plus")), ("rg-sp", Some("Anbernic RG-SP")), ("nobody-knows-it", None)];
        for (device, _) in NAMES {
            crate::paperplane::check_hosts_with(|cmd, h| { if h != "brick-card" { cmd.env("POCKETUI_DEVICE", device); } }, |h| {
                // The host's own process: which of the names it stands for says its environment.
                let device = std::env::var("POCKETUI_DEVICE").unwrap();
                let named = NAMES.iter().find(|(d, _)| *d == device).and_then(|(_, name)| *name);
                let name = if matches!(h, "brick-card" | "linux") { named.or(Some("TrimUI Brick")) } else { named };
                assert_eq!(crate::device::current().name_or_brick(), name, "{device} on {h}");
                assert_eq!(brick_long("1.1.0"), name.map_or("1.1.0".into(), |n| format!("1.1.0 for {n}")), "{device} on {h}");
                assert_eq!(brick_long("1.1.0-dev"), "1.1.0-dev");
            });
        }
    }

    #[cfg(feature = "brick")]
    #[test]
    fn a_brick_hotfix_updates_the_release_then_yields_to_the_next_release() {
        assert!(newer("0.3.0.1", "0.3.0"));
        assert!(!newer("0.3.0", "0.3.0.1"));
        assert!(newer("0.3.1", "0.3.0.1"));
        assert_eq!(brick_short("0.3.0.1"), "0.3.0.1");
        assert_eq!(brick_long("0.3.0.1"), "0.3.0.1 for TrimUI Brick");
    }

    /// A card from the public zip has no `app/update-url`: it must ask the Brick channel, never the ROCKNIX one (whose tarball is a
    /// ROCKNIX program folder). A private development card keeps its channel; outside the card (the NextUI pak) the ROCKNIX default stays.
    #[cfg(feature = "brick")]
    #[test]
    fn a_public_card_asks_the_brick_channel_and_a_development_card_its_own() {
        assert_eq!(default_url_from(None, true), BRICK_DEFAULT_URL);
        assert_eq!(default_url_from(Some("  ".into()), true), BRICK_DEFAULT_URL, "an empty update-url is no channel");
        assert_eq!(default_url_from(Some("https://beta.example/brick-updates/beta/update.json\n".into()), true), "https://beta.example/brick-updates/beta/update.json");
        assert_eq!(default_url_from(None, false), DEFAULT_URL);
        assert!(BRICK_DEFAULT_URL.starts_with("https://pocketui.xyz/updates/") && BRICK_DEFAULT_URL != DEFAULT_URL);
    }

    /// A port zip of a release has no `update-url`: it follows the releases' channel. A beta zip names the beta channel there.
    #[cfg(feature = "brick")]
    #[test]
    fn the_darkos_port_follows_the_releases_unless_its_folder_names_the_beta_channel() {
        assert_eq!(darkos_url_from(None), "https://pocketui.xyz/updates/darkos/update.json");
        assert_eq!(darkos_url_from(Some(" \n".into())), DARKOS_DEFAULT_URL, "an empty update-url is no channel");
        assert_eq!(darkos_url_from(Some("https://pocketui.xyz/updates/darkos-test/update.json\n".into())), "https://pocketui.xyz/updates/darkos-test/update.json");
        assert_ne!(DARKOS_DEFAULT_URL, BRICK_DEFAULT_URL);
        assert_ne!(BASEOS_DEFAULT_URL, BRICK_DEFAULT_URL);
        assert_ne!(BASEOS_DEFAULT_URL, DARKOS_DEFAULT_URL);
    }

    /// The BaseOS card asks its own list (never the Brick's, whose program folder cannot start there); a private card's
    /// `update-url` wins; its beta twin is the flat GitHub asset; a list for another target or with a system image is refused.
    #[cfg(feature = "brick")]
    #[test]
    fn the_baseos_card_asks_its_own_signed_channel_and_refuses_other_targets() {
        assert_eq!(baseos_url_from(None), "https://pocketui.xyz/updates/baseos/update.json");
        assert_eq!(baseos_url_from(Some(" \n".into())), BASEOS_DEFAULT_URL, "an empty update-url is no channel");
        assert_eq!(baseos_url_from(Some("file:///mnt/sdcard/feed/update.json\n".into())), "file:///mnt/sdcard/feed/update.json");
        assert_eq!(beta_url_for(BASEOS_DEFAULT_URL), Some(BETA_URL_BASEOS));
        let ok = br#"{"format":1,"target":"baseos-h700","app":null}"#;
        let m: Manifest = serde_json::from_slice(ok).unwrap();
        assert!(baseos_manifest(ok, m).is_ok());
        for bad in [&br#"{"format":1,"target":"darkos-port","app":null}"#[..], br#"{"format":1,"app":null}"#,
                    br#"{"format":1,"target":"baseos-h700","app":null,"os":{"version":"1","url":"o","sha256":"00","size":1}}"#] {
            let m: Manifest = serde_json::from_slice(bad).unwrap();
            let err = baseos_manifest(bad, m).unwrap_err();
            assert!(err.contains("not for pocket-ui on BaseOS"), "{err}");
        }
    }

    /// The dArkOS versions (docs/DARKOS.md "Versions"): a release is plain X.Y.Z, a beta the last public release + `-darkos-test-N`.
    /// `newer` counts only numbers, so a beta named after the NEXT release (0.5.0-darkos-test-7) would stay "newer" than 0.5.0 and
    /// never be offered it.
    #[test]
    fn darkos_betas_sort_below_the_next_release() {
        assert!(newer("0.4.2-darkos-test-7", "0.4.0-darkos-test-6"), "test-7 is offered to test-6");
        assert!(newer("0.5.0", "0.4.2-darkos-test-7"), "the release is offered to the beta");
        assert!(newer("0.5.0-darkos-test-1", "0.5.0"), "a beta after the release is newer than it");
        assert!(!newer("0.5.0", "0.5.0-darkos-test-7"), "the trap: a beta named after the coming release outranks it");
    }

    #[test]
    fn compares_versions_by_number_groups() {
        assert!(newer("0.10.0", "0.9.3"));
        assert!(newer("0.1.1", "0.1.0"));
        assert!(!newer("0.1.0", "0.1.0"));
        assert!(!newer("0.1.0", "0.1.0-local"));
        assert!(newer("20261101", "20261001"));
        assert!(newer("0.2.10", "0.2.9") && !newer("0.2.9", "0.2.10"), "numbers, not text");
        assert!(newer("1.0.0", "0.99.99"));
        assert!(!newer("", "0.2.0") && !newer("0.2.0", "0.2.0\n"));
        // SemVer pre-releases sort below the final release (`0.3.0 > 0.3.0-rc1`); build metadata (`+dev`) has no precedence.
        assert!(newer("0.3.0", "0.3.0-rc1") && !newer("0.3.0-rc1", "0.3.0"), "final release is newer than an rc");
        assert!(!newer("0.3.0", "0.3.0+dev") && !newer("0.3.0+dev", "0.3.0"));
        assert!(newer("0.3.0", "0.3"));
    }

    #[test]
    fn resolves_relative_urls_next_to_the_list() {
        assert_eq!(resolve("https://h/x/update.json", "a.tar.gz"), "https://h/x/a.tar.gz");
        assert_eq!(resolve("https://h/x/update.json", "https://o/b.tar"), "https://o/b.tar");
    }

    #[test]
    fn manifest_must_be_signed_by_our_key() {
        let key = SigningKey::from_bytes(&[3u8; 32]);
        let json = br#"{"format":1,"app":{"version":"0.2.0","url":"a.tar.gz","sha256":"00","size":1}}"#;
        let sig = base64::engine::general_purpose::STANDARD.encode(key.sign(json).to_bytes());
        let m = parse_manifest(json, &sig, &key.verifying_key().to_bytes()).unwrap();
        assert_eq!(m.app.unwrap().version, "0.2.0");
        assert!(m.os.is_none());
        let other = SigningKey::from_bytes(&[4u8; 32]).verifying_key().to_bytes();
        assert!(parse_manifest(json, &sig, &other).is_err());
    }

    #[test]
    fn refuses_rocknix_bootloader_update_script() {
        // The relevant lines of ROCKNIX's SM8250 usr/share/bootloader/update.sh (20261001).
        let rocknix = "mount -o remount,rw $BOOT_ROOT\n\
            if [ -d \"$SYSTEM_ROOT/usr/share/bootloader/rocknix_abl\" ]; then\n  cp $SYSTEM_ROOT/usr/share/bootloader/rocknix_abl/* $BOOT_ROOT/rocknix_abl\nfi\n\
            $SYSTEM_ROOT/usr/bin/updateabl\nsync\n";
        assert!(bootloader_check(Some(rocknix), None, false).is_err());
        assert!(bootloader_check(None, None, true).is_err(), "updateabl in the image is enough to refuse");
        assert!(bootloader_check(None, Some("dd if=x of=/dev/mmcblk0p1"), false).is_err());
        let ours = "# no updateabl here, only boot files on the SD card\nmount -o remount,rw $BOOT_ROOT\nsync\nmount -o remount,ro $BOOT_ROOT\n";
        assert!(bootloader_check(Some(ours), None, false).is_ok(), "comments don't count");
        assert!(bootloader_check(None, None, false).is_ok());
    }

    #[test]
    fn about_names_our_system_and_the_rocknix_underneath() {
        let rocknix = "OS_NAME=\"ROCKNIX\"\nOS_VERSION=\"20261001\"\nHW_DEVICE=\"SM8250\"\n";
        let brand = "NAME=pocket-ui OS\nVERSION=0.1.7\n";
        let line = |os: &str, brand: Option<&str>| os_brand_line(os, brand);
        assert_eq!(line(rocknix, Some(brand)).as_deref(), Some("pocket-ui OS 0.1.7 · built on ROCKNIX 20261001 (SM8250)"));
        assert_eq!(line(rocknix, None).as_deref(), Some("ROCKNIX 20261001 (SM8250)"), "a ROCKNIX card with pocket-ui added");
        assert_eq!(line(rocknix, Some("")).as_deref(), Some("ROCKNIX 20261001 (SM8250)"), "an empty file is no brand");
        assert_eq!(line(rocknix, Some("NAME=pocket-ui OS\n")).as_deref(), Some("pocket-ui OS · built on ROCKNIX 20261001 (SM8250)"));
        assert_eq!(line("OS_NAME=ROCKNIX\n", None).as_deref(), Some("ROCKNIX"));
        assert_eq!(line("", Some(brand)).as_deref(), Some("pocket-ui OS 0.1.7"), "os-release unreadable on our card");
        assert_eq!(line("NAME=\"Debian GNU/Linux\"\nVERSION_ID=\"13\"\n", None), None, "not ROCKNIX: no row");
        assert_eq!(line("", None), None);
    }

    #[test]
    fn reads_os_release_fields() {
        let text = "OS_NAME=\"ROCKNIX\"\nOS_VERSION=\"20261001\"\nHW_DEVICE=\"SM8250\"\n";
        assert_eq!(os_release_field(text, "OS_VERSION").as_deref(), Some("20261001"));
        assert_eq!(os_release_field(text, "HW_DEVICE").as_deref(), Some("SM8250"));
        assert_eq!(os_release_field(text, "HW"), None);
    }

    /// A release whose programs answer `--version`, served from a file:// URL.
    fn fake_release(dir: &Path, version: &str, works: bool) -> (Release, String) {
        fake_release_reporting(dir, version, works.then_some(version))
    }

    /// Like `fake_release`, but the programs print `reported` as their version (None: they fail).
    fn fake_release_reporting(dir: &Path, version: &str, reported: Option<&str>) -> (Release, String) {
        let src = dir.join(format!("src-{version}"));
        std::fs::create_dir_all(&src).unwrap();
        for bin in ["pocket-ui", "pocket-core"] {
            let script = match reported {
                Some(v) => format!("#!/bin/sh\necho {bin} {v}\n"),
                None => "#!/bin/sh\nexit 1\n".to_string(),
            };
            crate::testutil::write_executable(&src.join(bin), script);
        }
        let tar = dir.join(format!("pocket-ui-{version}.tar.gz"));
        assert!(Command::new("tar")
            .arg("-czf")
            .arg(&tar)
            .arg("-C")
            .arg(&src)
            .args(["pocket-ui", "pocket-core"])
            .status()
            .unwrap()
            .success());
        let data = std::fs::read(&tar).unwrap();
        let rel = Release {
            version: version.into(),
            url: format!("pocket-ui-{version}.tar.gz"),
            mirrors: Vec::new(),
            preferred_sources: Vec::new(),
            sha256: store::sha256_hex(&data),
            size: data.len() as u64,
            notes: String::new(),
        };
        (rel, format!("file://{}/update.json", dir.display()))
    }

    #[test]
    fn a_cancel_during_program_validation_still_finishes_the_app_install() {
        let dir = TestDir::new("update-late-cancel");
        let root = dir.join("root");
        let (mut rel, url) = fake_release(&dir, "9.8.7", true);
        let (ready, resume) = (dir.join("validating"), dir.join("resume"));
        let quote = |p: &Path| format!("'{}'", p.to_string_lossy().replace('\'', "'\\''"));
        crate::testutil::write_executable(&dir.join("src-9.8.7/pocket-ui"), format!(
            "#!/bin/sh\n: > {}\ni=0\nwhile [ ! -e {} ] && [ \"$i\" -lt 600 ]; do i=$((i+1)); sleep 0.1; done\n[ -e {} ] || exit 1\necho 'pocket-ui 9.8.7'\n",
            quote(&ready), quote(&resume), quote(&resume)));
        let tar = dir.join("pocket-ui-9.8.7.tar.gz");
        assert!(Command::new("tar").arg("-czf").arg(&tar).arg("-C").arg(dir.join("src-9.8.7"))
            .args(["pocket-ui", "pocket-core"]).status().unwrap().success());
        let bytes = std::fs::read(tar).unwrap();
        rel.size = bytes.len() as u64;
        rel.sha256 = store::sha256_hex(&bytes);
        // Unblocks the owned installer even when the assertion below panics.
        struct Resume(PathBuf);
        impl Drop for Resume { fn drop(&mut self) { let _ = std::fs::write(&self.0, b"resume"); } }
        let cancel = Cancel::new();
        std::thread::scope(|scope| {
            let worker = scope.spawn(|| install_app(&rel, &url, &root, &cancel, &|_| {}));
            let unblock = Resume(resume.clone());
            let deadline = Instant::now() + crate::testutil::timeout(Duration::from_secs(60));
            while !ready.exists() && !worker.is_finished() && Instant::now() < deadline {
                std::thread::sleep(Duration::from_millis(10));
            }
            assert!(ready.exists(), "the new program reached validation");
            cancel.cancel();
            drop(unblock);
            worker.join().unwrap().unwrap();
        });
        assert!(cancel.is_cancelled());
        assert_eq!(link_target(&root.join("current")).as_deref(), Some("releases/9.8.7"));
        assert_eq!(std::fs::read_to_string(root.join("update-pending")).unwrap(), "9.8.7");
    }

    /// The page's bar moves while the app is unpacked and written to the card, not only while it downloads
    /// ("ewig zeigen preparing update ohne progressbar").
    #[test]
    fn an_app_install_reports_real_progress_while_it_unpacks_and_writes_to_the_card() {
        let dir = TestDir::new("update-progress");
        let root = dir.join("root");
        let (rel, url) = fake_release(&dir, "9.1.0", true);
        let cancel = Cancel::new();
        let seen = Arc::new(std::sync::Mutex::new(Vec::new()));
        let records = Arc::clone(&seen);
        cancel.observe(move |s| records.lock().unwrap().push(s));
        install_app(&rel, &url, &root, &cancel, &|_| {}).unwrap();
        let seen = seen.lock().unwrap();
        runtime::assert_step_progress(&seen, Step::Unpacking, WorkerPhase::Unpacking);
        runtime::assert_step_progress(&seen, Step::Installing, WorkerPhase::Flushing);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn hakux_ota_installs_only_on_xbox_capable_devices_and_repairs_or_skips_when_current() {
        let dir = TestDir::new("update-hakux-gate");
        let make_hakux_tar = |ver: &str, core: &[u8]| -> Release {
            let stage = dir.join(format!("hakux-src-{ver}"));
            let h = stage.join("hakux");
            std::fs::create_dir_all(h.join("licenses")).unwrap();
            let info = format!("display_version = \"{ver}\"\nsavestate = \"false\"\n");
            std::fs::write(h.join("hakux_libretro.so"), core).unwrap();
            std::fs::write(h.join("hakux_libretro.info"), &info).unwrap();
            std::fs::write(h.join("licenses/COPYING"), b"gpl3").unwrap();
            let sums = format!(
                "{}  ./hakux_libretro.so\n{}  ./hakux_libretro.info\n{}  ./licenses/COPYING\n",
                store::sha256_hex(core),
                store::sha256_hex(info.as_bytes()),
                store::sha256_hex(b"gpl3"),
            );
            std::fs::write(h.join("SHA256SUMS"), sums).unwrap();
            let tar = dir.join(format!("pocket-ui-hakux-{ver}-aarch64.tar.gz"));
            assert!(Command::new("tar")
                .arg("-czf")
                .arg(&tar)
                .arg("-C")
                .arg(&stage)
                .arg("hakux")
                .status()
                .unwrap()
                .success());
            let data = std::fs::read(&tar).unwrap();
            Release {
                version: ver.into(),
                url: format!("pocket-ui-hakux-{ver}-aarch64.tar.gz"),
                mirrors: Vec::new(),
                preferred_sources: Vec::new(),
                sha256: store::sha256_hex(&data),
                size: data.len() as u64,
                notes: String::new(),
            }
        };

        let (app_rel, url) = fake_release(&dir, "9.2.0", true);
        let hakux_rel = make_hakux_tar("0.38.0", b"\x7fELF hakux-038");

        // 1. Non-Xbox devices NEVER download or install hakuX, even when manifest.hakux points to a missing file.
        let mut missing_hakux = hakux_rel.clone();
        missing_hakux.url = "does-not-exist-hakux.tar.gz".into();
        for weak in ["rg35xx-plus", "r36s", "rg353m", "rg-ds-plus", "rp-classic"] {
            let root = dir.join(format!("weak-{weak}"));
            let dev = crate::device::from_override(weak);
            assert!(!crate::hakux::supported(&dev), "{weak}");
            install_app_with_hakux_for(&app_rel, Some(&missing_hakux), &url, &root, &dev, &Cancel::new(), &|_| {})
                .unwrap_or_else(|e| panic!("{weak} must ignore hakux: {e}"));
            assert!(!root.join("hakux").exists(), "{weak} must not create /storage/pocket-ui/hakux");
            assert_eq!(link_target(&root.join("current")).as_deref(), Some("releases/9.2.0"));
        }

        // 2. Xbox-capable devices fail closed (leaving pre-existing `current` untouched) if `hakux` is missing
        //    from the manifest or its companion archive cannot be downloaded while no verified core exists.
        let fail_root = dir.join("capable-missing-asset");
        let miniv2 = crate::device::from_override("miniv2");
        assert!(crate::hakux::supported(&miniv2));
        let (prev_rel, prev_url) = fake_release(&dir, "9.1.0", true);
        install_app_with_hakux_for(&prev_rel, Some(&hakux_rel), &prev_url, &fail_root, &miniv2, &Cancel::new(), &|_| {}).unwrap();
        assert_eq!(link_target(&fail_root.join("current")).as_deref(), Some("releases/9.1.0"));
        std::fs::remove_dir_all(fail_root.join("hakux")).unwrap();
        assert!(install_app_with_hakux_for(&app_rel, None, &url, &fail_root, &miniv2, &Cancel::new(), &|_| {}).is_err());
        assert_eq!(link_target(&fail_root.join("current")).as_deref(), Some("releases/9.1.0"), "missing manifest.hakux must not switch current");
        assert!(install_app_with_hakux_for(&app_rel, Some(&missing_hakux), &url, &fail_root, &miniv2, &Cancel::new(), &|_| {}).is_err());
        assert_eq!(link_target(&fail_root.join("current")).as_deref(), Some("releases/9.1.0"), "failed hakux fetch must not switch current");

        // 3. Xbox-capable devices install hakux cleanly when missing, skip downloading when already current,
        //    and repair/upgrade when damaged, missing SHA256SUMS (legacy truncated core), or older.
        for capable in ["miniv2", "rp6", "rg556"] {
            let root = dir.join(format!("cap-{capable}"));
            let dev = crate::device::from_override(capable);
            assert!(crate::hakux::supported(&dev), "{capable}");
            install_app_with_hakux_for(&app_rel, Some(&hakux_rel), &url, &root, &dev, &Cancel::new(), &|_| {}).unwrap();
            assert_eq!(std::fs::read(root.join("hakux/hakux_libretro.so")).unwrap(), b"\x7fELF hakux-038");
            assert!(!root.join("releases/9.2.0/hakux").exists(), "hakux lives once at root/hakux, not duplicated per release");

            // Already current + valid sums: skips downloading hakux even if its URL is unreachable.
            let (app_rel2, url2) = fake_release(&dir, "9.2.1", true);
            install_app_with_hakux_for(&app_rel2, Some(&missing_hakux), &url2, &root, &dev, &Cancel::new(), &|_| {}).unwrap();
            assert_eq!(link_target(&root.join("current")).as_deref(), Some("releases/9.2.1"));

            // Legacy core without SHA256SUMS whose binary is truncated (still starts with \x7fELF): must repair!
            std::fs::remove_file(root.join("hakux/SHA256SUMS")).unwrap();
            std::fs::write(root.join("hakux/hakux_libretro.so"), b"\x7fELF truncated-legacy").unwrap();
            assert!(crate::hakux::needs_update(&root, "0.38.0"));
            let (app_rel_leg, url_leg) = fake_release(&dir, "9.2.2", true);
            install_app_with_hakux_for(&app_rel_leg, Some(&hakux_rel), &url_leg, &root, &dev, &Cancel::new(), &|_| {}).unwrap();
            assert_eq!(std::fs::read(root.join("hakux/hakux_libretro.so")).unwrap(), b"\x7fELF hakux-038");
            assert!(root.join("hakux/SHA256SUMS").is_file());

            // Unversioned legacy core (info lacks display_version, no SHA256SUMS): needs_update and seeder agree & repair!
            std::fs::remove_file(root.join("hakux/SHA256SUMS")).unwrap();
            std::fs::write(root.join("hakux/hakux_libretro.info"), b"savestate = \"false\"\n").unwrap();
            std::fs::write(root.join("hakux/hakux_libretro.so"), b"\x7fELF unversioned-legacy").unwrap();
            assert!(crate::hakux::needs_update(&root, "0.38.0"));
            let (app_rel_unv, url_unv) = fake_release(&dir, "9.2.2.1", true);
            install_app_with_hakux_for(&app_rel_unv, Some(&hakux_rel), &url_unv, &root, &dev, &Cancel::new(), &|_| {}).unwrap();
            assert_eq!(std::fs::read(root.join("hakux/hakux_libretro.so")).unwrap(), b"\x7fELF hakux-038");
            assert!(root.join("hakux/SHA256SUMS").is_file());
            assert!(!crate::hakux::needs_update(&root, "0.38.0"));

            // Damaged core with SHA256SUMS: repaired on next update.
            std::fs::write(root.join("hakux/hakux_libretro.so"), b"\x7fELF corrupted").unwrap();
            assert!(crate::hakux::needs_update(&root, "0.38.0"));
            let (app_rel3, url3) = fake_release(&dir, "9.2.3", true);
            install_app_with_hakux_for(&app_rel3, Some(&hakux_rel), &url3, &root, &dev, &Cancel::new(), &|_| {}).unwrap();
            assert_eq!(std::fs::read(root.join("hakux/hakux_libretro.so")).unwrap(), b"\x7fELF hakux-038");

            // Newer hakux version offered: upgrades atomically.
            let hakux_next = make_hakux_tar("0.39.0", b"\x7fELF hakux-039");
            let (app_rel4, url4) = fake_release(&dir, "9.2.4", true);
            install_app_with_hakux_for(&app_rel4, Some(&hakux_next), &url4, &root, &dev, &Cancel::new(), &|_| {}).unwrap();
            assert_eq!(std::fs::read(root.join("hakux/hakux_libretro.so")).unwrap(), b"\x7fELF hakux-039");
        }
    }

    #[test]
    fn installs_switches_and_keeps_the_previous_version() {
        let dir = TestDir::new("update");
        let root = dir.join("root");
        std::fs::create_dir_all(&root).unwrap();
        // A flat dev install.
        std::fs::write(root.join("pocket-ui"), "old").unwrap();
        std::fs::write(root.join("pocket-core"), "old").unwrap();

        let (rel, url) = fake_release(&dir, "9.1.0", true);
        install_app(&rel, &url, &root, &Cancel::new(), &|_| {}).unwrap();
        assert_eq!(link_target(&root.join("current")).unwrap(), "releases/9.1.0");
        assert_eq!(link_target(&root.join("previous")).unwrap(), format!("releases/{}-local", app_version()));
        assert!(std::fs::read_to_string(root.join("pocket-ui")).unwrap().contains("9.1.0"), "root link follows current");
        assert_eq!(std::fs::read_to_string(root.join("update-pending")).unwrap(), "9.1.0");
        confirm_running(&root);
        assert!(root.join("update-pending").exists(), "the old version must not confirm the new one");

        let (rel2, url2) = fake_release(&dir, "9.2.0", true);
        install_app(&rel2, &url2, &root, &Cancel::new(), &|_| {}).unwrap();
        assert_eq!(link_target(&root.join("previous")).unwrap(), "releases/9.1.0");
        assert!(!root.join(format!("releases/{}-local", app_version())).exists(), "older releases are pruned");

        // A build that doesn't run is refused and nothing changes.
        let (bad, url3) = fake_release(&dir, "9.3.0", false);
        assert!(install_app(&bad, &url3, &root, &Cancel::new(), &|_| {}).is_err());
        assert_eq!(link_target(&root.join("current")).unwrap(), "releases/9.2.0");

        // A damaged download is refused.
        let (mut wrong, url4) = fake_release(&dir, "9.4.0", true);
        wrong.sha256 = "0".repeat(64);
        assert!(install_app(&wrong, &url4, &root, &Cancel::new(), &|_| {}).is_err());
        assert_eq!(link_target(&root.join("current")).unwrap(), "releases/9.2.0");
    }

    /// B4: a release with a link in it is refused; setuid bits and odd modes don't survive.
    #[test]
    fn release_with_links_is_refused_and_modes_are_normalised() {
        use std::os::unix::fs::PermissionsExt;
        let mode = |p: &Path| std::fs::symlink_metadata(p).unwrap().permissions().mode() & 0o7777;
        let dir = TestDir::new("update-b4");
        let root = dir.join("root");
        std::fs::create_dir_all(&root).unwrap();
        // Repacks a working release with `extra` added next to the programs.
        let repack = |version: &str, extra: &dyn Fn(&Path)| -> (Release, String) {
            let (mut rel, url) = fake_release(&dir, version, true);
            let src = dir.join(format!("src-{version}"));
            extra(&src);
            let tar = dir.join(format!("pocket-ui-{version}.tar.gz"));
            assert!(Command::new("tar").env("COPYFILE_DISABLE", "1").arg("-czf").arg(&tar).arg("-C").arg(&src).arg(".").status().unwrap().success());
            let data = std::fs::read(&tar).unwrap();
            rel.sha256 = store::sha256_hex(&data);
            rel.size = data.len() as u64;
            (rel, url)
        };

        let (rel, url) = repack("9.1.0", &|src| std::os::unix::fs::symlink("/etc", src.join("etc")).unwrap());
        assert!(install_app(&rel, &url, &root, &Cancel::new(), &|_| {}).is_err(), "a release with a symlink is refused");
        assert!(!root.join("releases/9.1.0").exists());

        let (rel, url) = repack("9.2.0", &|src| {
            std::fs::set_permissions(src.join("pocket-core"), std::fs::Permissions::from_mode(0o4755)).unwrap();
            std::fs::write(src.join("notes.txt"), "n").unwrap();
            std::fs::set_permissions(src.join("notes.txt"), std::fs::Permissions::from_mode(0o600)).unwrap();
        });
        install_app(&rel, &url, &root, &Cancel::new(), &|_| {}).unwrap();
        assert_eq!(mode(&root.join("releases/9.2.0/pocket-core")), 0o755, "no setuid");
        assert_eq!(mode(&root.join("releases/9.2.0/notes.txt")), 0o644);
        assert_eq!(mode(&root.join("releases/9.2.0")), 0o755);
    }

    // -----------------------------------------------------------------------------------------
    // Helpers for the tests below

    /// A scratch directory that is removed again when the test ends.
    struct TempDir(crate::testutil::TestDir);

    impl TempDir {
        fn new(name: &str) -> Self {
            let dir = TestDir::new(&format!("update-{name}"));
            TempDir(dir)
        }

        fn path(&self) -> &Path {
            &self.0
        }
    }


    /// An executable shell script `dir/name`; returns its path.
    fn script(dir: &Path, name: &str, body: &str) -> String {
        let path = dir.join(name);
        crate::testutil::write_executable(&path, format!("#!/bin/sh\n{body}\n"));
        path.to_string_lossy().into_owned()
    }

    /// A curl that runs `body`, with `$out` set to the file given after `-o`.
    fn fake_curl(dir: &Path, body: &str) -> String {
        script(dir, "curl", &format!("while [ $# -gt 0 ]; do [ \"$1\" = -o ] && out=$2; shift; done\n{body}"))
    }

    fn pid_alive(pid: i32) -> bool {
        // SAFETY: signal 0 only checks that the process exists.
        unsafe { libc::kill(pid, 0) == 0 }
    }

    // -----------------------------------------------------------------------------------------
    // B11: an update counts as working once it has presented a frame, not after a timer

    #[test]
    fn health_verdict_waits_confirms_or_gives_up() {
        let w = Duration::from_secs(20);
        assert_eq!(health_verdict(false, Duration::ZERO, w), Verdict::Wait);
        assert_eq!(health_verdict(false, Duration::from_secs(13), w), Verdict::Wait, "13 s without a frame is no reason to confirm");
        assert_eq!(health_verdict(false, w - Duration::from_millis(1), w), Verdict::Wait);
        assert_eq!(health_verdict(false, w, w), Verdict::GiveUp);
        assert_eq!(health_verdict(false, Duration::from_secs(300), w), Verdict::GiveUp);
        assert_eq!(health_verdict(true, Duration::ZERO, w), Verdict::Confirm, "a frame confirms at once");
        assert_eq!(health_verdict(true, Duration::from_secs(300), w), Verdict::Confirm, "a late frame still beats the watchdog");
    }

    #[test]
    fn update_is_confirmed_when_the_first_frame_appears() {
        use std::sync::atomic::AtomicUsize;
        let tmp = TempDir::new("health-ok");
        std::fs::write(tmp.path().join("update-pending"), app_version()).unwrap();
        let polls = AtomicUsize::new(0);
        let pending = tmp.path().join("update-pending");
        let presented = || {
            let n = polls.fetch_add(1, Ordering::SeqCst);
            if n < 8 {
                assert!(pending.exists(), "update-pending must stay until the frame is there");
            }
            n >= 8
        };
        let start = Instant::now();
        let release = release_with_player(tmp.path(), Some(app_version()));
        assert_eq!(watch_health(tmp.path(), &release, start, &presented, Duration::ZERO, Duration::from_secs(30)), Health::Confirmed);
        assert!(!pending.exists(), "confirmed: the launcher keeps this version");
        assert!(polls.load(Ordering::SeqCst) >= 9, "waited for the frame instead of a timer");
    }

    /// A release folder whose pocket-core says `reported` as its version (None: a 0-byte file, as a power cut leaves a
    /// program the kernel had not written back yet).
    fn release_with_player(dir: &Path, reported: Option<&str>) -> PathBuf {
        let release = dir.join("release");
        std::fs::create_dir_all(&release).unwrap();
        let body = reported.map_or_else(String::new, |v| format!("#!/bin/sh\necho pocket-core {v}\n"));
        crate::testutil::write_executable(&release.join("pocket-core"), body);
        release
    }

    /// An update whose player is empty (a power cut right after an older pocket-ui installed it without syncing), of
    /// another version or missing is not kept, although pocket-ui itself shows its picture: the launcher goes back.
    #[test]
    fn a_new_version_whose_player_does_not_start_is_not_kept() {
        for (case, reported) in [("empty", None), ("other version", Some("0.0.1")), ("missing", Some("-"))] {
            let tmp = TempDir::new("health-broken");
            let pending = tmp.path().join("update-pending");
            std::fs::write(&pending, app_version()).unwrap();
            let release = release_with_player(tmp.path(), reported);
            if case == "missing" {
                std::fs::remove_file(release.join("pocket-core")).unwrap();
            }
            assert_eq!(watch_health(tmp.path(), &release, Instant::now(), &|| true, Duration::ZERO, Duration::from_secs(30)), Health::Broken, "{case}");
            assert!(pending.exists(), "{case}: update-pending stays, so the launcher rolls back");
        }
    }

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_hanging_before_the_first_frame_times_out_and_leaves_update_pending_for_the_launcher() {
        let tmp = TempDir::new("health-hang");
        let pending = tmp.path().join("update-pending");
        std::fs::write(&pending, app_version()).unwrap();
        let start = Instant::now();
        assert_eq!(watch_health(tmp.path(), tmp.path(), start, &|| false, Duration::from_millis(10), Duration::from_millis(200)), Health::TimedOut);
        assert!(start.elapsed() >= Duration::from_millis(200), "not before the deadline: {:?}", start.elapsed());
        assert!(start.elapsed() < crate::testutil::timeout(Duration::from_secs(10)), "{:?}", start.elapsed());
        assert!(pending.exists(), "the launcher rolls back only while update-pending is there");
        // The deadline counts from the start of the process, not from when the watcher began.
        let long_ago = Instant::now() - Duration::from_secs(3600);
        assert_eq!(watch_health(tmp.path(), tmp.path(), long_ago, &|| false, Duration::from_millis(10), Duration::from_secs(20)), Health::TimedOut);
    }

    #[test]
    fn nothing_is_watched_when_this_version_is_not_pending() {
        let tmp = TempDir::new("health-none");
        let never = || -> bool { panic!("must not even look for a frame") };
        assert_eq!(watch_health(tmp.path(), tmp.path(), Instant::now(), &never, Duration::from_millis(10), Duration::from_millis(50)), Health::NotPending);
        std::fs::write(tmp.path().join("update-pending"), "99.0.0").unwrap();
        assert_eq!(watch_health(tmp.path(), tmp.path(), Instant::now(), &never, Duration::from_millis(10), Duration::from_millis(50)), Health::NotPending);
        assert!(tmp.path().join("update-pending").exists(), "another version's marker is left alone");
    }

    #[test]
    fn frame_flag_is_set_by_mark_frame_presented() {
        // Process-wide, so this is the only test that touches it.
        assert!(!frame_presented());
        mark_frame_presented();
        assert!(frame_presented());
    }

    #[test]
    fn watchdog_exit_is_a_code_the_launcher_rolls_back_on() {
        assert_ne!(WATCHDOG_EXIT, 0);
        assert_ne!(WATCHDOG_EXIT, RESTART_CODE);
        // The launcher's own codes (0 and its CODE_* lines) are the only ones it does not treat as a failed start, and
        // a failed start of a version with update-pending is rolled back.
        let launcher = include_str!("../deploy/run-pocket-ui.sh");
        let special: Vec<i32> = launcher.lines().filter_map(|l| l.strip_prefix("CODE_")?.split_once('=')?.1.parse().ok()).collect();
        assert!(special.contains(&RESTART_CODE), "CODE_UPDATE in {special:?}");
        assert!(!special.contains(&WATCHDOG_EXIT), "{special:?}");
        assert!(launcher.contains(r#"if [ "$stage" = normal ] && can_roll_back; then"#), "launcher rolls back on a failed start");
        assert_eq!(RESTART_CODE, 75);
        assert!(WATCHDOG_AFTER >= Duration::from_secs(10) && WATCHDOG_AFTER <= Duration::from_secs(60));
    }

    #[test]
    fn confirm_running_removes_the_marker_of_this_version_only() {
        let tmp = TempDir::new("confirm");
        let pending = tmp.path().join("update-pending");
        confirm_running(tmp.path()); // nothing there: no panic
        std::fs::write(&pending, format!("{}\n", app_version())).unwrap();
        confirm_running(tmp.path());
        assert!(!pending.exists(), "the version that was installed confirms itself");
        std::fs::write(&pending, "99.0.0").unwrap();
        confirm_running(tmp.path());
        assert!(pending.exists(), "another version's marker stays");
    }

    // -----------------------------------------------------------------------------------------
    // Exact version check

    #[test]
    fn version_output_must_match_exactly() {
        assert!(reports_version("pocket-ui 1.2.3\n", "pocket-ui", "1.2.3"));
        assert!(reports_version("pocket-core 1.2.3\r\n", "pocket-core", "1.2.3"));
        assert!(!reports_version("pocket-ui 11.2.3\n", "pocket-ui", "1.2.3"), "11.2.3 is not 1.2.3");
        assert!(!reports_version("pocket-ui 1.2.34\n", "pocket-ui", "1.2.3"));
        assert!(!reports_version("pocket-ui 1.2.3-evil\n", "pocket-ui", "1.2.3"));
        assert!(!reports_version("pocket-core 1.2.3\n", "pocket-ui", "1.2.3"), "the other program's name");
        assert!(!reports_version("error: pocket-ui 1.2.3 failed\n", "pocket-ui", "1.2.3"));
        assert!(!reports_version("", "pocket-ui", "1.2.3"));
    }

    #[test]
    fn install_refuses_a_build_whose_version_only_contains_the_promised_one() {
        let tmp = TempDir::new("exact-version");
        let root = tmp.path().join("root");
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(root.join("pocket-ui"), "old").unwrap();
        std::fs::write(root.join("pocket-core"), "old").unwrap();
        // The list promises 1.2.3; the programs say 11.2.3.
        let (rel, url) = fake_release_reporting(tmp.path(), "1.2.3", Some("11.2.3"));
        let err = install_app(&rel, &url, &root, &Cancel::new(), &|_| {}).unwrap_err();
        assert!(err.contains("doesn't start"), "{err}");
        assert!(!root.join("update-pending").exists());
        assert!(!root.join("releases/1.2.3").exists());
    }

    // -----------------------------------------------------------------------------------------
    // Downloads: timeouts, size limit, cancel

    fn strs(args: &[OsString]) -> Vec<String> {
        args.iter().map(|a| a.to_string_lossy().into_owned()).collect()
    }

    fn has_pair(args: &[String], key: &str, value: &str) -> bool {
        args.windows(2).any(|w| w[0] == key && w[1] == value)
    }

    #[test]
    fn curl_gets_timeouts_and_the_size_from_the_signed_list() {
        let args = strs(&download_args(&TOOLS, "https://h/u.tar.gz", Path::new("/d/u.tar.gz"), 1234));
        assert!(has_pair(&args, "--connect-timeout", "20"), "{args:?}");
        assert!(args[0].contains('L'), "follows redirects (GitHub Releases to its download host): {args:?}");
        assert!(has_pair(&args, "--proto", "=https,file"), "https (or a file on the card) only: {args:?}");
        assert!(has_pair(&args, "--proto-redir", "=https"), "a redirect may only lead to https: {args:?}");
        assert!(has_pair(&args, "--speed-limit", "1"), "{args:?}");
        assert!(has_pair(&args, "--speed-time", "30"), "{args:?}");
        assert!(has_pair(&args, "--max-filesize", "1234"), "{args:?}");
        assert!(has_pair(&args, "-C", "-"), "still resumes: {args:?}");
        assert!(has_pair(&args, "--max-time", "310"), "the worker ends a source first and says why: {args:?}");
        assert!(has_pair(&args, "-o", "/d/u.tar.gz"), "{args:?}");
        assert_eq!(args.last().unwrap(), "https://h/u.tar.gz");
        let unknown = strs(&download_args(&TOOLS, "u", Path::new("/d/f"), 0));
        assert!(!unknown.iter().any(|a| a == "--max-filesize"), "no limit when the size is unknown: {unknown:?}");
    }

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_cancel_stops_curl_and_returns_quickly() {
        let tmp = TempDir::new("cancel");
        let curl = fake_curl(tmp.path(), "echo $$ > \"$out.pid\"\nexec sleep 5");
        let tools = Tools { curl: &curl, unsquashfs: "unsquashfs", ..TOOLS };
        let dest = tmp.path().join("f.tar.gz");
        let cancel = Cancel::new();
        let flag = cancel.clone();
        let pidfile = tmp.path().join("f.tar.gz.pid");
        let t = std::thread::spawn(move || {
            // Cancel once curl is really running (the machine may be busy).
            while !pidfile.exists() {
                std::thread::sleep(Duration::from_millis(10));
            }
            std::thread::sleep(Duration::from_millis(200));
            flag.cancel();
        });
        let start = Instant::now();
        let err = download(&tools, "https://h/f", &dest, 1000, &cancel, &|_| {}).unwrap_err();
        t.join().unwrap();
        assert!(err.to_lowercase().contains("cancel"), "{err}");
        assert!(start.elapsed() < crate::testutil::timeout(Duration::from_secs(4)), "{:?}", start.elapsed());
        let pid: i32 = std::fs::read_to_string(tmp.path().join("f.tar.gz.pid")).unwrap().trim().parse().unwrap();
        assert!(!pid_alive(pid), "curl was killed and collected");
    }

    #[test]
    #[ignore = "timing tier: scripts/test-timing.sh (serial)"]
    fn timing_a_download_larger_than_announced_is_stopped_and_removed() {
        let tmp = TempDir::new("oversize");
        let curl = fake_curl(tmp.path(), "echo $$ > \"$out.pid\"\nhead -c 5000 /dev/zero > \"$out\"\nexec sleep 5");
        let tools = Tools { curl: &curl, unsquashfs: "unsquashfs", ..TOOLS };
        let dest = tmp.path().join("f.tar.gz");
        let start = Instant::now();
        let err = download(&tools, "https://h/f", &dest, 1000, &Cancel::new(), &|_| {}).unwrap_err();
        assert!(err.contains("larger than announced"), "{err}");
        assert!(start.elapsed() < crate::testutil::timeout(Duration::from_secs(4)), "{:?}", start.elapsed());
        assert!(!dest.exists(), "the oversized file is not left behind");
        let pid: i32 = std::fs::read_to_string(tmp.path().join("f.tar.gz.pid")).unwrap().trim().parse().unwrap();
        assert!(!pid_alive(pid));
        // A file exactly as large as announced is fine.
        let curl = fake_curl(tmp.path(), "head -c 1000 /dev/zero > \"$out\"");
        let tools = Tools { curl: &curl, unsquashfs: "unsquashfs", ..TOOLS };
        download(&tools, "https://h/f", &dest, 1000, &Cancel::new(), &|_| {}).unwrap();
        assert_eq!(std::fs::metadata(&dest).unwrap().len(), 1000);
    }

    #[test]
    fn curl_exit_codes_map_to_messages() {
        let tmp = TempDir::new("exit-codes");
        let dest = tmp.path().join("f");
        let run = |code: i32| {
            let curl = fake_curl(tmp.path(), &format!("exit {code}"));
            let tools = Tools {
                curl: &curl,
                unsquashfs: "unsquashfs",
                ..TOOLS
            };
            download(&tools, "https://h/f", &dest, 1000, &Cancel::new(), &|_| {})
        };
        assert!(run(0).is_ok());
        assert!(run(33).is_ok(), "the server can't resume but the file is complete");
        assert!(run(63).unwrap_err().contains("larger than announced"), "curl's own --max-filesize");
        assert!(run(28).unwrap_err().contains("stopped responding"), "timeout");
        assert!(
            run(22).unwrap_err().contains("isn't on the server"),
            "404: a release file that was never uploaded"
        );
        assert!(run(1).unwrap_err().contains("isn't https"), "a redirect to plain http");
        assert!(run(23).unwrap_err().contains("SD card is full"), "curl couldn't write: a full card is not a Wi-Fi problem");
    }

    /// A full card is said before anything is downloaded, with what is missing, and the update never takes the room the next
    /// save needs.
    #[test]
    fn an_app_update_needs_room_for_itself_and_leaves_room_for_saves() {
        let mb = 1u64 << 20;
        assert!(room_for_app(15 * mb, 0, None).is_ok(), "a card that can't be asked is not refused");
        assert!(room_for_app(15 * mb, 0, Some(200 * mb)).is_ok());
        // 15 MB to load, 45 MB unpacked, 32 MB left over: 92 MB.
        let err = room_for_app(15 * mb, 0, Some(80 * mb)).unwrap_err();
        assert_eq!(err, "The SD card is too full for this update: it needs 12 MB more. Nothing was changed.");
        assert!(room_for_app(15 * mb, 0, Some(92 * mb)).is_ok());
        // A download that is already there counts.
        assert!(room_for_app(15 * mb, 15 * mb, Some(77 * mb)).is_ok());
        assert!(room_for_app(15 * mb, 15 * mb, Some(76 * mb)).is_err());
    }

    /// With the clock in the past (a flat battery, no network time yet) the secure connection fails: that is said, not Wi-Fi.
    #[test]
    fn a_wrong_clock_is_named_when_the_secure_connection_fails() {
        for code in CURL_TLS {
            assert_eq!(clock_reason(Some(code), true), Some(CLOCK_WRONG));
            assert_eq!(clock_reason(Some(code), false), None, "the clock is fine: something else");
        }
        assert_eq!(clock_reason(Some(6), true), None, "no name lookup is not the clock");
        assert_eq!(clock_reason(None, true), None);
        assert!(CLOCK_WRONG.contains("Settings › System › Advanced › Time"));
    }

    #[test]
    fn only_https_and_files_on_the_card_are_fetched() {
        assert!(scheme_allowed(TOOLS.protocols, "https://pocketui.xyz/updates/stable/update.json"));
        assert!(scheme_allowed(TOOLS.protocols, "HTTPS://pocketui.xyz/u.json"));
        assert!(scheme_allowed(TOOLS.protocols, "file:///storage/channel/update.json"));
        assert!(!scheme_allowed(TOOLS.protocols, "http://pocketui.xyz/updates/stable/update.json"));
        assert!(!scheme_allowed(TOOLS.protocols, "ftp://h/u.json"));
        assert!(!scheme_allowed(TOOLS.protocols, "pocketui.xyz/u.json"));
        assert!(DEFAULT_URL.starts_with("https://pocketui.xyz/updates/"), "the public channel: {DEFAULT_URL}");

        // Refused before curl runs: this curl would fail the test if it were started.
        let tmp = TempDir::new("https-only");
        let curl = fake_curl(tmp.path(), "touch \"$0.ran\"; exit 0");
        let tools = Tools {
            curl: &curl,
            unsquashfs: "unsquashfs",
            ..TOOLS
        };
        let key = SigningKey::from_bytes(&[3u8; 32]).verifying_key().to_bytes();
        assert!(fetch_manifest_with(&tools, "http://pocketui.xyz/u.json", &key)
            .unwrap_err()
            .contains("https://"));
        let rel = Release {
            version: "1".into(),
            url: "http://h/a.tar.gz".into(),
            mirrors: Vec::new(),
            preferred_sources: Vec::new(),
            sha256: "0".repeat(64),
            size: 1,
            notes: String::new(),
        };
        let err = download_checked(&tools, &rel, "https://pocketui.xyz/u.json", &tmp.path().join("a"), &Cancel::new(), &|_| {}).unwrap_err();
        assert!(err.contains("isn't on https"), "{err}");
        assert!(!Path::new(&format!("{curl}.ran")).exists(), "curl was not started");
    }

    #[test]
    fn a_missing_list_is_not_called_a_wifi_problem() {
        let tmp = TempDir::new("fetch-codes");
        let key = SigningKey::from_bytes(&[3u8; 32]).verifying_key().to_bytes();
        let run = |code: i32| {
            let curl = fake_curl(tmp.path(), &format!("exit {code}"));
            let tools = Tools { curl: &curl, unsquashfs: "unsquashfs", ..TOOLS };
            fetch_manifest_with(&tools, DEFAULT_URL, &key).unwrap_err()
        };
        assert!(run(22).contains("No updates published yet"), "404 before the first release is published");
        assert!(run(1).contains("isn't https"));
        assert!(run(6).contains("Check Wi-Fi"), "could not resolve the host");
    }

    /// A small HTTP server on 127.0.0.1 for the real curl, the way GitHub Releases serves a file: the release URL
    /// answers 302 with the download host's address, which serves the bytes (and a range of them, for a resume).
    /// Returns its base URL; the thread ends with the test process.
    fn serve(files: Vec<(&'static str, Vec<u8>)>, redirect_to: Option<&'static str>) -> String {
        use std::io::{BufRead, BufReader, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let cdn = redirect_to.map(|scheme| format!("{scheme}://{}", listener.local_addr().unwrap()));
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let (mut path, mut from) = (String::new(), 0usize);
                let mut line = String::new();
                while reader.read_line(&mut line).is_ok_and(|n| n > 0) && line != "\r\n" {
                    if let Some(p) = line.strip_prefix("GET ") {
                        path = p.split(' ').next().unwrap_or("").to_string();
                    }
                    if let Some(r) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        from = r.trim().trim_end_matches('-').parse().unwrap_or(0);
                    }
                    line.clear();
                }
                let reply = if let (Some(asset), Some(cdn)) = (path.strip_prefix("/releases/download/"), &cdn) {
                    format!("HTTP/1.1 302 Found\r\nLocation: {cdn}/cdn/{asset}?token=short-lived\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").into_bytes()
                } else {
                    // The download host keeps only the file name (GitHub's has an id there instead).
                    let path = path.split('?').next().unwrap_or("");
                    let name = path.strip_prefix("/cdn/").map_or(path.to_string(), |p| format!("/{}", p.rsplit('/').next().unwrap_or("")));
                    match files.iter().find(|(n, _)| *n == name.as_str()) {
                        Some((_, data)) if from > 0 && from < data.len() => {
                            let mut r = format!(
                                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                                data.len() - 1,
                                data.len(),
                                data.len() - from
                            )
                            .into_bytes();
                            r.extend_from_slice(&data[from..]);
                            r
                        }
                        Some((_, data)) => {
                            let mut r = format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", data.len()).into_bytes();
                            r.extend_from_slice(data);
                            r
                        }
                        None => b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".to_vec(),
                    }
                };
                let _ = stream.write_all(&reply);
            }
        });
        base
    }

    /// Whether the tests with the real curl can run. With POCKETUI_REQUIRE_CURL=1 (a release check) a machine without
    /// curl fails them instead of leaving them out.
    pub(super) fn real_curl() -> bool {
        let ok = Command::new("curl").arg("--version").output().is_ok_and(|o| o.status.success());
        if !ok {
            assert!(std::env::var("POCKETUI_REQUIRE_CURL").as_deref() != Ok("1"), "POCKETUI_REQUIRE_CURL=1, but this machine has no curl");
            eprintln!("no curl on this machine: skipped");
        }
        ok
    }

    /// One request as the server saw it: the path, the first byte asked for, the status and the body bytes sent.
    #[derive(Clone, Debug, PartialEq)]
    pub(super) struct Hit {
        pub(super) path: String,
        pub(super) from: Option<usize>,
        pub(super) status: u16,
        pub(super) sent: usize,
    }

    pub(super) fn hit(path: &str, from: Option<usize>, status: u16, sent: usize) -> Hit {
        Hit { path: path.into(), from, status, sent }
    }

    pub(super) enum Reply {
        Redirect(u16, String),
        File(Vec<u8>),
        /// A request from the start gets this many bytes and then loses the line.
        Cut(usize, Vec<u8>),
        /// 404 until the switch is on; the function runs before each 404 goes out.
        #[cfg_attr(not(feature = "brick"), allow(dead_code))]
        Late(Arc<AtomicBool>, Box<dyn Fn() + Send>, Vec<u8>),
    }

    /// A server on 127.0.0.1 that writes down every request. The thread ends with the test process.
    pub(super) struct HopServer {
        pub(super) base: String,
        hits: Arc<std::sync::Mutex<Vec<Hit>>>,
    }

    impl HopServer {
        /// `routes` gets the server's own address, for the redirects.
        pub(super) fn new(routes: impl FnOnce(&str) -> Vec<(&'static str, Reply)>) -> HopServer {
            use std::io::{BufRead, BufReader, Write};
            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let base = format!("http://{}", listener.local_addr().unwrap());
            let routes = routes(&base);
            let hits = Arc::new(std::sync::Mutex::new(Vec::<Hit>::new()));
            let log = hits.clone();
            std::thread::spawn(move || {
                for mut stream in listener.incoming().flatten() {
                    // A TLS greeting has no line end: don't wait for one.
                    stream.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
                    let mut reader = BufReader::new(stream.try_clone().unwrap());
                    let (mut path, mut from, mut line) = (String::new(), None, String::new());
                    while reader.read_line(&mut line).is_ok_and(|n| n > 0) && line != "\r\n" {
                        if let Some(p) = line.strip_prefix("GET ") {
                            path = p.split([' ', '?']).next().unwrap_or("").to_string();
                        }
                        if let Some(r) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                            from = r.trim().trim_end_matches('-').parse::<usize>().ok();
                        }
                        line.clear();
                    }
                    let gone = |status| (status, "Content-Length: 0\r\n".to_string(), &[][..]);
                    let file = |data: &'_ [u8]| match from {
                        None => (200, format!("Content-Length: {}\r\n", data.len())),
                        Some(at) if at < data.len() => (206, format!("Content-Range: bytes {at}-{}/{}\r\nContent-Length: {}\r\n", data.len() - 1, data.len(), data.len() - at)),
                        Some(_) => (416, format!("Content-Range: bytes */{}\r\nContent-Length: 0\r\n", data.len())),
                    };
                    let (status, head, body): (u16, String, &[u8]) = match routes.iter().find(|(p, _)| *p == path).map(|(_, reply)| reply) {
                        None => gone(404),
                        Some(Reply::Redirect(status, to)) => (*status, format!("Location: {to}\r\nContent-Length: 0\r\n"), &[]),
                        Some(Reply::Late(ready, missed, _)) if !ready.load(Ordering::SeqCst) => {
                            missed();
                            gone(404)
                        }
                        Some(Reply::Cut(at, data)) if from.is_none() => (200, format!("Content-Length: {}\r\n", data.len()), &data[..*at]),
                        Some(Reply::File(data) | Reply::Cut(_, data) | Reply::Late(_, _, data)) => {
                            let (status, head) = file(data);
                            (status, head, &data[from.unwrap_or(0).min(data.len())..])
                        }
                    };
                    log.lock().unwrap().push(Hit { path, from, status, sent: body.len() });
                    let _ = stream.write_all(format!("HTTP/1.1 {status} Test\r\n{head}Connection: close\r\n\r\n").as_bytes()).and_then(|()| stream.write_all(body));
                }
            });
            HopServer { base, hits }
        }

        /// The requests since the last call.
        pub(super) fn take_hits(&self) -> Vec<Hit> {
            std::mem::take(&mut *self.hits.lock().unwrap())
        }

        /// `data` as the signed list names it, at `path` of this server.
        pub(super) fn release(&self, path: &str, data: &[u8]) -> Release {
            Release { version: "9.9.9".into(), url: format!("{}{path}", self.base), mirrors: Vec::new(), preferred_sources: Vec::new(),
                sha256: store::sha256_hex(data), size: data.len() as u64, notes: String::new() }
        }
    }

    /// The test server speaks plain http; everything else is the production setting.
    pub(super) const HTTP_TOOLS: Tools<'static> = Tools { protocols: "=http", redirects: "=http", ..TOOLS };

    fn numbers(step: u32) -> Vec<u8> {
        (0..200_000u32).map(|i| (i * step % 251) as u8).collect()
    }

    /// The website sends a device on to the release (307), the release to its download host (302).
    #[test]
    fn real_curl_resumes_through_two_redirects() {
        if !real_curl() {
            return;
        }
        let app = numbers(7);
        let server = HopServer::new(|base| vec![
            ("/updates/app", Reply::Redirect(307, format!("{base}/releases/app"))),
            ("/releases/app", Reply::Redirect(302, format!("{base}/cdn/app?token=short-lived"))),
            ("/cdn/app", Reply::File(app.clone())),
        ]);
        let tmp = TempDir::new("two-redirects");
        let dest = tmp.path().join("app.tar.gz");
        std::fs::write(&dest, &app[..70_000]).unwrap();
        download_checked(&HTTP_TOOLS, &server.release("/updates/app", &app), "", &dest, &Cancel::new(), &|_| {}).unwrap();
        let from = Some(70_000);
        assert_eq!(server.take_hits(), [hit("/updates/app", from, 307, 0), hit("/releases/app", from, 302, 0), hit("/cdn/app", from, 206, 130_000)]);
        assert_eq!(std::fs::read(&dest).unwrap(), app);
    }

    #[test]
    fn other_bytes_of_the_same_length_behind_two_redirects_are_deleted() {
        if !real_curl() {
            return;
        }
        let server = HopServer::new(|base| vec![
            ("/updates/app", Reply::Redirect(307, format!("{base}/releases/app"))),
            ("/releases/app", Reply::Redirect(302, format!("{base}/cdn/app"))),
            ("/cdn/app", Reply::File(numbers(11))),
        ]);
        let tmp = TempDir::new("wrong-bytes");
        let dest = tmp.path().join("app.tar.gz");
        let result = download_checked(&HTTP_TOOLS, &server.release("/updates/app", &numbers(7)), "", &dest, &Cancel::new(), &|_| {});
        assert_eq!(server.take_hits(), [hit("/updates/app", None, 307, 0), hit("/releases/app", None, 302, 0), hit("/cdn/app", None, 200, 200_000)]);
        assert!(result.as_ref().is_err_and(|e| e.contains("failed verification")), "{result:?}");
        assert!(!dest.exists());
    }

    /// curl before 8 ends with its HTTP error when a kept download is complete already (416 with `Content-Range: bytes */N`).
    #[test]
    fn a_complete_kept_download_is_used_when_curl_reports_an_http_error() {
        let tmp = TempDir::new("complete-416");
        let curl = fake_curl(tmp.path(), "echo asked >> \"$(dirname \"$0\")/log\"; exit 22");
        let tools = Tools { curl: &curl, ..TOOLS };
        let app = numbers(7);
        let rel = Release { version: "9.9.9".into(), url: "https://example.org/app".into(), mirrors: Vec::new(), preferred_sources: Vec::new(),
            sha256: store::sha256_hex(&app), size: app.len() as u64, notes: String::new() };
        let dest = tmp.path().join("app.tar.gz");
        let run = |kept: &[u8]| {
            std::fs::write(&dest, kept).unwrap();
            download_checked(&tools, &rel, "", &dest, &Cancel::new(), &|_| {})
        };
        run(&app).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), app);
        assert!(run(&app[..70_000]).unwrap_err().contains("isn't on the server"), "a part of a file is not the file");
        assert!(run(&numbers(11)).is_err() && !dest.exists(), "other bytes of the same length are never kept");
        assert_eq!(std::fs::read_to_string(tmp.path().join("log")).unwrap().lines().count(), 4, "the bad file was asked for once more from the start");
    }

    /// Only the redirect rule may stop the second hop here: `protocols` allows its scheme, `redirects` does not. The roles
    /// are swapped (http is the good one), so that no certificate is needed.
    #[test]
    fn a_second_redirect_to_a_forbidden_scheme_is_not_followed() {
        if !real_curl() {
            return;
        }
        let app = numbers(7);
        let server = HopServer::new(|base| vec![
            ("/updates/app", Reply::Redirect(307, format!("{base}/releases/app"))),
            ("/releases/app", Reply::Redirect(302, format!("{}/cdn/app", base.replace("http:", "https:")))),
        ]);
        let tmp = TempDir::new("second-hop");
        let dest = tmp.path().join("app.tar.gz");
        let tools = Tools { protocols: "=http,https", redirects: "=http", ..TOOLS };
        let err = download_checked(&tools, &server.release("/updates/app", &app), "", &dest, &Cancel::new(), &|_| {}).unwrap_err();
        assert!(err.contains("isn't https"), "{err}");
        assert_eq!(server.take_hits(), [hit("/updates/app", None, 307, 0), hit("/releases/app", None, 302, 0)]);
        assert!(!dest.exists() || std::fs::metadata(&dest).unwrap().len() == 0, "nothing of the file was fetched");
    }

    /// The tests above leave themselves out on a machine without curl, unless a release check asks for them.
    #[test]
    fn a_machine_without_curl_fails_where_curl_is_required() {
        let empty = TempDir::new("no-curl");
        let run = |required: Option<&str>| {
            let mut test = Command::new(std::env::current_exe().unwrap());
            test.args(["--exact", "update::tests::real_curl_resumes_through_two_redirects"]).env("PATH", empty.path()).env_remove("POCKETUI_REQUIRE_CURL");
            if let Some(value) = required {
                test.env("POCKETUI_REQUIRE_CURL", value);
            }
            let out = test.output().unwrap();
            (out.status.success(), format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr)))
        };
        let (ok, text) = run(None);
        assert!(ok && text.contains("1 passed"), "{text}");
        let (ok, text) = run(Some("1"));
        assert!(!ok && text.contains("this machine has no curl"), "{text}");
    }

    #[test]
    fn real_curl_follows_the_release_redirect_resumes_and_checks_the_hash() {
        if !real_curl() {
            return;
        }
        let key = SigningKey::from_bytes(&[3u8; 32]);
        let app: Vec<u8> = (0..200_000u32).map(|i| (i * 7 % 251) as u8).collect();
        let base_placeholder = "BASE";
        let json = format!(
            r#"{{"format":1,"app":{{"version":"9.9.9","url":"{base_placeholder}/releases/download/v9.9.9/app.tar.gz","sha256":"{}","size":{}}}}}"#,
            store::sha256_hex(&app),
            app.len()
        );
        // The list names the release URL on the same server, so it needs the port first: a second server for it.
        let assets = serve(vec![("/app.tar.gz", app.clone()), ("/bad.tar.gz", vec![0u8; 200_000])], Some("http"));
        let json = json.replace(base_placeholder, &assets).into_bytes();
        let sig = base64::engine::general_purpose::STANDARD.encode(key.sign(&json).to_bytes()).into_bytes();
        let site = serve(vec![("/updates/stable/update.json", json), ("/updates/stable/update.json.sig", sig)], None);
        // The test server speaks plain http; everything else is the production setting.
        let tools = Tools { protocols: "=http,file", redirects: "=http", ..TOOLS };
        let url = format!("{site}/updates/stable/update.json");
        let m = fetch_manifest_with(&tools, &url, &key.verifying_key().to_bytes()).unwrap();
        let rel = m.app.unwrap();
        assert!(rel.url.contains("/releases/download/"), "absolute release URL: {}", rel.url);

        let tmp = TempDir::new("real-curl");
        let dest = tmp.path().join("app.tar.gz");
        download_checked(&tools, &rel, &url, &dest, &Cancel::new(), &|_| {}).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), app, "redirect followed, bytes checked");

        // A partial file from an interrupted try is resumed with a range request through the redirect.
        std::fs::write(&dest, &app[..70_000]).unwrap();
        download_checked(&tools, &rel, &url, &dest, &Cancel::new(), &|_| {}).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), app, "resumed and checked");

        // Other bytes behind the redirect: refused and deleted.
        let bad = Release { url: rel.url.replace("app.tar.gz", "bad.tar.gz"), ..rel.clone() };
        let _ = std::fs::remove_file(&dest);
        let err = download_checked(&tools, &bad, &url, &dest, &Cancel::new(), &|_| {}).unwrap_err();
        assert!(err.contains("failed verification"), "{err}");
        assert!(!dest.exists());

        // A part with junk in it (a power cut on a FAT card can leave that): continued, refused, and once more from nothing.
        let mut junk = app[..70_000].to_vec();
        junk[60_000..].fill(0);
        std::fs::write(&dest, &junk).unwrap();
        download_checked(&tools, &rel, &url, &dest, &Cancel::new(), &|_| {}).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), app, "the player's next try works");
        std::fs::remove_file(&dest).unwrap();

        // An asset that was never uploaded: GitHub's 404 behind the release URL.
        let missing = Release { url: rel.url.replace("app.tar.gz", "gone.tar.gz"), ..rel.clone() };
        let err = download_checked(&tools, &missing, &url, &dest, &Cancel::new(), &|_| {}).unwrap_err();
        assert!(err.contains("isn't on the server"), "{err}");

        // With the production redirect rule, a redirect to plain http is not followed.
        let strict = Tools { protocols: "=http,file", ..TOOLS };
        let err = download_checked(&strict, &rel, &url, &dest, &Cancel::new(), &|_| {}).unwrap_err();
        assert!(err.contains("isn't https"), "{err}");
        assert!(!dest.exists() || std::fs::metadata(&dest).unwrap().len() == 0, "nothing of the file was fetched");
    }

    /// Android's way: no curl on the device (the starter pack died with "No such file or directory").
    /// A stand-in for the Activity's HTTPS: `file://` copies in two halves; "slow" waits for the stop file.
    fn fake_bridge(url: &str, dest: &Path, size: u64, stop: &Path) -> Result<(), String> {
        if url.ends_with("/slow") {
            for _ in 0..100 {
                if stop.exists() { return Err("Download cancelled".into()); }
                std::thread::sleep(Duration::from_millis(20));
            }
            return Err("never stopped".into());
        }
        let bytes = std::fs::read(url.strip_prefix("file://").ok_or("https only")?).map_err(|e| e.to_string())?;
        assert_eq!(bytes.len() as u64, size, "the bridge is told the exact size");
        let have = std::fs::metadata(dest).map_or(0, |m| m.len()) as usize;
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(dest).map_err(|e| e.to_string())?;
        std::io::Write::write_all(&mut f, &bytes[have..]).map_err(|e| e.to_string())
    }

    #[test]
    fn the_android_build_downloads_through_the_bridge_without_curl() {
        assert_eq!(TOOLS.bridge.is_some(), cfg!(target_os = "android"), "Android's build downloads through the Activity");
        let tmp = TempDir::new("bridge");
        let data: Vec<u8> = (0..5000u32).map(|i| i as u8).collect();
        std::fs::write(tmp.path().join("game.zip"), &data).unwrap();
        let rel = Release { version: "1".into(), url: format!("file://{}/game.zip", tmp.path().display()), mirrors: vec![],
            preferred_sources: vec![], sha256: store::sha256_hex(&data), size: data.len() as u64, notes: String::new() };
        let tools = Tools { curl: "/no/curl/on/android", bridge: Some(fake_bridge), ..TOOLS };
        let dest = tmp.path().join("work/game.download");
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        std::fs::write(&dest, &data[..1200]).unwrap();
        let seen = std::sync::atomic::AtomicU64::new(0);
        download_checked(&tools, &rel, "file:///", &dest, &Cancel::new(), &|n| seen.store(n, Ordering::SeqCst)).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), data, "a partial file is continued, then checked");
        assert_eq!(seen.load(Ordering::SeqCst), data.len() as u64);
        assert!(!tmp.path().join("work/game.download.stop").exists());
        // B: the stop file is put down, the bridge ends, the player reads the usual words, no stop file is left.
        let cancel = Cancel::new();
        let slow = tmp.path().join("slow.download");
        let stopper = { let c = cancel.clone(); std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(100)); c.cancel(); }) };
        let err = download(&tools, "https://h/slow", &slow, 10, &cancel, &|_| ()).unwrap_err();
        stopper.join().unwrap();
        assert_eq!(err, "Download cancelled.");
        assert!(!tmp.path().join("slow.download.stop").exists());
        // A failure is said in the player's words, never the bridge's own text.
        let err = download(&tools, "https://h/missing", &tmp.path().join("m"), 10, &Cancel::new(), &|_| ()).unwrap_err();
        assert_eq!(err, "Download failed. Check Wi-Fi.");
    }

    #[test]
    fn download_reports_the_bytes_so_far() {
        let tmp = TempDir::new("progress");
        let curl = fake_curl(tmp.path(), "head -c 700 /dev/zero > \"$out\"");
        let tools = Tools {
            curl: &curl,
            unsquashfs: "unsquashfs",
            ..TOOLS
        };
        let seen = std::sync::atomic::AtomicU64::new(0);
        download(&tools, "https://h/f", &tmp.path().join("f"), 1000, &Cancel::new(), &|n| {
            seen.store(n, Ordering::SeqCst)
        })
        .unwrap();
        assert_eq!(seen.load(Ordering::SeqCst), 700);
    }

    #[test]
    fn download_checked_resumes_a_short_partial_file_and_drops_an_oversized_one() {
        let tmp = TempDir::new("resume");
        let data = b"0123456789";
        let rel = Release {
            version: "1".into(),
            url: "f".into(),
            mirrors: Vec::new(),
            preferred_sources: Vec::new(),
            sha256: store::sha256_hex(data),
            size: 10,
            notes: String::new(),
        };
        let dest = tmp.path().join("f");
        // curl that "resumes": appends what is missing after the first `have` bytes.
        let resume = "have=$(wc -c < \"$out\" 2>/dev/null || echo 0)\nhave=$((have + 0))\nprintf 0123456789 | tail -c +$((have + 1)) >> \"$out\"";
        let curl = fake_curl(tmp.path(), resume);
        let tools = Tools {
            curl: &curl,
            unsquashfs: "unsquashfs",
            ..TOOLS
        };
        std::fs::write(&dest, "0123").unwrap();
        download_checked(&tools, &rel, "file:///x/update.json", &dest, &Cancel::new(), &|_| {}).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), data, "the 4 bytes already there were kept");
        // More bytes than the list says can't be a valid start: begin again.
        std::fs::write(&dest, "0123456789abcdef").unwrap();
        download_checked(&tools, &rel, "file:///x/update.json", &dest, &Cancel::new(), &|_| {}).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), data);
        // A resumed corrupt prefix retries the same source cleanly. Its cancellation window reopens for that attempt.
        std::fs::write(&dest, "xxxx").unwrap();
        let cancel = Cancel::new();
        let phases = Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = Arc::clone(&phases);
        cancel.observe(move |snapshot| seen.lock().unwrap().push(snapshot));
        download_checked(&tools, &rel, "file:///x/update.json", &dest, &cancel, &|_| {}).unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), data);
        let phases = phases.lock().unwrap();
        let checked = phases.iter().position(|s| s.phase == WorkerPhase::CheckingDownload).unwrap();
        assert!(phases[checked + 1..].iter().any(|s| s.phase == WorkerPhase::Connecting && s.cancel_effective));
    }

    #[test]
    fn download_checked_refuses_wrong_size_or_hash_and_removes_the_file() {
        let tmp = TempDir::new("damaged");
        let dest = tmp.path().join("f");
        let curl = fake_curl(tmp.path(), "printf 0123456789 > \"$out\"");
        let tools = Tools {
            curl: &curl,
            unsquashfs: "unsquashfs",
            ..TOOLS
        };
        let good = store::sha256_hex(b"0123456789");
        for (sha, size) in [(good.clone(), 9), (good.clone(), 11), ("0".repeat(64), 10)] {
            let rel = Release {
                version: "1".into(),
                url: "f".into(),
                mirrors: Vec::new(),
                preferred_sources: Vec::new(),
                sha256: sha,
                size,
                notes: String::new(),
            };
            let err = download_checked(&tools, &rel, "file:///x/update.json", &dest, &Cancel::new(), &|_| {}).unwrap_err();
            // One byte too many may also be seen while curl still runs (under load), which `download` refuses itself.
            let too_large_while_running = size == 9 && err.contains("larger than announced");
            assert!(err.contains("failed verification") || too_large_while_running, "{err}");
            assert!(!dest.exists());
        }
        // The hash in the list may be upper case.
        let rel = Release {
            version: "1".into(),
            url: "f".into(),
            mirrors: Vec::new(),
            preferred_sources: Vec::new(),
            sha256: good.to_uppercase(),
            size: 10,
            notes: String::new(),
        };
        download_checked(&tools, &rel, "file:///x/update.json", &dest, &Cancel::new(), &|_| {}).unwrap();
    }

    #[test]
    fn a_stuck_update_stops_blocking_auto_sleep_after_the_cap() {
        let t = Instant::now();
        assert!(!busy_blocks_sleep(None, t), "nothing running");
        assert!(busy_blocks_sleep(Some(t), t));
        assert!(busy_blocks_sleep(Some(t), t + Duration::from_secs(29 * 60)));
        assert!(!busy_blocks_sleep(Some(t), t + BUSY_BLOCKS_SLEEP_FOR));
        assert!(!busy_blocks_sleep(Some(t), t + Duration::from_secs(3 * 3600)));
    }

    // -----------------------------------------------------------------------------------------
    // The OS update path. `unsquashfs` is replaced by a script that reads a tiny text "image"
    // (FILE <path> / content / END blocks), so everything around the real tool is exercised:
    // the tar handling, the checks on os-release, the bootloader guard and the staging.

    const FAKE_UNSQUASHFS: &str = r#"mode=$1; img=$2; path=$3
[ -f "$img" ] || exit 1
case "$mode" in
-cat)
  awk -v p="$path" '$1=="FILE"{on=($2==p); if(on)found=1; next} $1=="END"{on=0; next} on{print} END{exit (found?0:1)}' "$img" ;;
-lls)
  grep -q '^FAIL_LIST' "$img" && exit 1
  echo "drwxr-xr-x root/root 0 2026-10-01 00:00 squashfs-root"
  awk '$1=="FILE"{print "-rw-r--r-- root/root 1 2026-10-01 00:00 squashfs-root/" $2} $1=="LINK"{print "lrwxrwxrwx root/root 1 2026-10-01 00:00 squashfs-root/" $2 " -> " $3}' "$img" ;;
*) exit 2 ;;
esac"#;

    const CURRENT: &str = "OS_NAME=\"ROCKNIX\"\nOS_VERSION=\"20261001\"\nHW_DEVICE=\"SM8250\"\nHW_ARCH=\"aarch64\"\n";

    fn os_release(version: &str, device: &str, arch: &str) -> String {
        format!("OS_NAME=\"ROCKNIX\"\nOS_VERSION=\"{version}\"\nHW_DEVICE=\"{device}\"\nHW_ARCH=\"{arch}\"\n")
    }

    /// The text image with the given files.
    fn image(files: &[(&str, &str)]) -> String {
        files.iter().map(|(p, c)| format!("FILE {p}\n{c}\nEND\n")).collect()
    }

    /// A ROCKNIX-style update tar around `system`; `complete: false` leaves out KERNEL.md5.
    fn os_tar(dir: &Path, version: &str, system: &str, complete: bool) -> (Release, String) {
        let top = format!("ROCKNIX-SM8250.aarch64-{version}");
        let target = dir.join("os-src").join(&top).join("target");
        std::fs::create_dir_all(&target).unwrap();
        std::fs::write(target.join("SYSTEM"), system).unwrap();
        std::fs::write(target.join("KERNEL"), "kernel").unwrap();
        std::fs::write(target.join("SYSTEM.md5"), "x  SYSTEM\n").unwrap();
        if complete {
            std::fs::write(target.join("KERNEL.md5"), "x  KERNEL\n").unwrap();
        }
        let tar = dir.join(format!("{top}.tar"));
        assert!(Command::new("tar")
            .arg("-cf")
            .arg(&tar)
            .arg("-C")
            .arg(dir.join("os-src"))
            .arg(&top)
            .status()
            .unwrap()
            .success());
        let data = std::fs::read(&tar).unwrap();
        let rel = Release {
            version: version.into(),
            url: format!("{top}.tar"),
            mirrors: Vec::new(),
            preferred_sources: Vec::new(),
            sha256: store::sha256_hex(&data),
            size: data.len() as u64,
            notes: String::new(),
        };
        (rel, format!("file://{}/update.json", dir.display()))
    }

    fn good_system(version: &str) -> String {
        image(&[
            ("etc/os-release", &os_release(version, "SM8250", "aarch64")),
            ("usr/share/bootloader/update.sh", "# only boot files\nmount -o remount,rw $BOOT_ROOT\nsync\n"),
        ])
    }

    /// Runs `check_os_tar` on `system` with the fake unsquashfs, checking nothing of `os_compat` (`Needs::none`).
    fn check(tmp: &TempDir, version: &str, system: &str, complete: bool) -> Result<String, String> {
        let unsquashfs = script(tmp.path(), "unsquashfs", FAKE_UNSQUASHFS);
        let tools = Tools { curl: "curl", unsquashfs: &unsquashfs, ..TOOLS };
        let (rel, _) = os_tar(tmp.path(), version, system, complete);
        let work = tmp.path().join("work");
        let result = check_os_tar(&tools, &tmp.path().join(&rel.url), &work, Some(CURRENT), &Needs::none());
        assert!(!work.exists(), "the unpacked copy is removed again");
        let c = result?;
        match c.refusal() {
            Some(r) => Err(r),
            None => Ok(c.version),
        }
    }

    #[test]
    fn os_check_accepts_a_matching_system_and_reports_its_version() {
        let tmp = TempDir::new("os-ok");
        assert_eq!(check(&tmp, "20261101", &good_system("20261101"), true).unwrap(), "20261101");
    }

    #[test]
    fn os_check_reads_os_release_from_usr_lib_too() {
        let tmp = TempDir::new("os-usr-lib");
        let system = image(&[("usr/lib/os-release", &os_release("20261101", "SM8250", "aarch64"))]);
        assert_eq!(check(&tmp, "20261101", &system, true).unwrap(), "20261101");
    }

    #[test]
    fn os_check_refuses_an_incomplete_tar() {
        let tmp = TempDir::new("os-incomplete");
        let err = check(&tmp, "20261101", &good_system("20261101"), false).unwrap_err();
        assert!(err.contains("not a complete system update"), "{err}");
    }

    #[test]
    fn os_check_refuses_a_system_without_version_information() {
        let tmp = TempDir::new("os-noversion");
        let err = check(&tmp, "20261101", &image(&[("etc/hostname", "x")]), true).unwrap_err();
        assert!(err.contains("no version information"), "{err}");
    }

    #[test]
    fn os_check_refuses_another_device_or_architecture() {
        let tmp = TempDir::new("os-device");
        for (device, arch) in [("SM8550", "aarch64"), ("SM8250", "arm"), ("SM8550", "arm")] {
            let system = image(&[("etc/os-release", &os_release("20261101", device, arch))]);
            let err = check(&tmp, "20261101", &system, true).unwrap_err();
            assert!(err.contains("different device"), "{device} {arch}: {err}");
        }
    }

    #[test]
    fn os_check_refuses_a_system_that_ships_updateabl() {
        let tmp = TempDir::new("os-updateabl");
        let system = image(&[("etc/os-release", &os_release("20261101", "SM8250", "aarch64")), ("usr/bin/updateabl", "binary")]);
        let err = check(&tmp, "20261101", &system, true).unwrap_err();
        assert!(err.contains("rewrites the internal bootloader"), "{err}");
    }

    #[test]
    fn os_check_looks_for_the_exact_updateabl_path() {
        let tmp = TempDir::new("os-lookalike");
        let system = image(&[
            ("etc/os-release", &os_release("20261101", "SM8250", "aarch64")),
            ("usr/bin/updateabl.bak", "x"),
            ("opt/usr/bin/updateabl", "x"),
        ]);
        assert!(check(&tmp, "20261101", &system, true).is_ok());
    }

    #[test]
    fn os_check_refuses_bootloader_scripts_from_the_image() {
        let tmp = TempDir::new("os-scripts");
        let rocknix = "mount -o remount,rw $BOOT_ROOT\n$SYSTEM_ROOT/usr/bin/updateabl\nsync";
        let system = image(&[("etc/os-release", &os_release("20261101", "SM8250", "aarch64")), ("usr/share/bootloader/update.sh", rocknix)]);
        let err = check(&tmp, "20261101", &system, true).unwrap_err();
        assert!(err.contains("would touch the bootloader"), "{err}");
        let canupdate = "dd if=x of=/dev/mmcblk0p1";
        let system = image(&[("etc/os-release", &os_release("20261101", "SM8250", "aarch64")), ("usr/share/bootloader/canupdate.sh", canupdate)]);
        let err = check(&tmp, "20261101", &system, true).unwrap_err();
        assert!(err.contains("would touch the bootloader"), "{err}");
    }

    #[test]
    fn os_check_refuses_when_the_image_cannot_be_listed() {
        let tmp = TempDir::new("os-list-fails");
        let system = format!("{}FAIL_LIST\n", good_system("20261101"));
        let err = check(&tmp, "20261101", &system, true).unwrap_err();
        assert!(err.contains("can't be opened for checking"), "{err}");
    }

    #[test]
    fn tar_entries_refuses_unsafe_paths_and_unreadable_files() {
        let tmp = TempDir::new("tar-entries");
        let sub = tmp.path().join("sub");
        std::fs::create_dir_all(&sub).unwrap();
        std::fs::write(tmp.path().join("outside.txt"), "x").unwrap();
        std::fs::write(sub.join("inside.txt"), "x").unwrap();
        let tar_of = |name: &str, base: &Path, entry: &str| {
            let tar = tmp.path().join(name);
            assert!(Command::new("tar").arg("-cPf").arg(&tar).arg("-C").arg(base).arg(entry).status().unwrap().success());
            tar
        };
        let fine = tar_of("fine.tar", &sub, "inside.txt");
        assert_eq!(tar_entries(&fine).unwrap(), vec!["inside.txt".to_string()]);
        let parent = tar_of("parent.tar", &sub, "../outside.txt");
        assert!(tar_entries(&parent).unwrap_err().contains("unsafe paths"));
        let absolute = tar_of("absolute.tar", &sub, &sub.join("inside.txt").to_string_lossy());
        assert!(tar_entries(&absolute).unwrap_err().contains("unsafe paths"));
        std::fs::write(tmp.path().join("not.tar"), "this is not a tar file").unwrap();
        assert!(tar_entries(&tmp.path().join("not.tar")).unwrap_err().contains("can't be read"));
    }

    /// stage_os_in with the fake unsquashfs; returns (staging, update_dir) inside `tmp`.
    fn stage(tmp: &TempDir, rel: &Release, url: &str, current: &str) -> (PathBuf, PathBuf, Result<Option<String>, String>) {
        stage_with(tmp, rel, url, current, &Needs::none())
    }

    fn stage_with(tmp: &TempDir, rel: &Release, url: &str, current: &str, needs: &Needs) -> (PathBuf, PathBuf, Result<Option<String>, String>) {
        let unsquashfs = script(tmp.path(), "unsquashfs", FAKE_UNSQUASHFS);
        let tools = Tools { curl: "curl", unsquashfs: &unsquashfs, ..TOOLS };
        let (staging, update_dir) = (tmp.path().join("staging"), tmp.path().join("storage-update"));
        let result = stage_os_in(&tools, &staging, &update_dir, current, needs, rel, url, &Cancel::new(), &|_| {});
        (staging, update_dir, result)
    }

    /// Needs that ask for runemu.sh (refused without it) and nmcli (a note without it).
    fn some_needs() -> Needs {
        const FILES: &[os_compat::FileNeed] = &[
            os_compat::FileNeed { any_of: &["usr/bin/runemu.sh"], what: "no game would start", level: os_compat::Level::Blocks },
            os_compat::FileNeed { any_of: &["usr/bin/nmcli"], what: "Wi-Fi networks can't be joined", level: os_compat::Level::Warns },
        ];
        Needs { files: FILES, ..Needs::none() }
    }

    #[test]
    fn staging_refuses_a_system_pocket_ui_cannot_run_on_and_notes_what_it_loses() {
        let tmp = TempDir::new("stage-compat");
        let os = os_release("20261101", "SM8250", "aarch64");
        let without_runemu = image(&[("etc/os-release", &os), ("usr/bin/nmcli", "x")]);
        let (rel, url) = os_tar(tmp.path(), "20261101", &without_runemu, true);
        let (_, update_dir, result) = stage_with(&tmp, &rel, &url, CURRENT, &some_needs());
        let err = result.unwrap_err();
        assert_eq!(err, "This system update would break pocket-ui (/usr/bin/runemu.sh is missing: no game would start). It was not installed.");
        assert!(staged_os_in(&update_dir).is_none(), "never handed to the initramfs");
        let tmp = TempDir::new("stage-compat-note");
        let without_nmcli = format!("{}LINK usr/bin/runemu.sh runemu-real.sh\nFILE usr/bin/runemu-real.sh\nx\nEND\n", image(&[("etc/os-release", &os)]));
        let (rel, url) = os_tar(tmp.path(), "20261101", &without_nmcli, true);
        let (_, update_dir, result) = stage_with(&tmp, &rel, &url, CURRENT, &some_needs());
        assert_eq!(result.unwrap().as_deref(), Some("Note: /usr/bin/nmcli is missing: Wi-Fi networks can't be joined."));
        assert!(staged_os_in(&update_dir).is_some(), "staged, with the note; runemu.sh found through its link");
    }

    #[test]
    fn staging_refuses_updates_that_remove_sd_boot_directories() {
        let os = os_release("20261101", "SM8250", "aarch64");
        for (hook, script) in [
            ("update.sh", r#"[ -d "$BOOT_ROOT/boot" ] && rm -rf "$BOOT_ROOT/boot""#),
            ("update.sh", r#"[ -d "$BOOT_ROOT/EFI" ] && rm -rf "$BOOT_ROOT/EFI""#),
            ("canupdate.sh", r#"rm -rf -- "${BOOT_ROOT}/EFI/""#),
            ("update.sh", "rm -rf /flash/boot/*"),
        ] {
            let tmp = TempDir::new("stage-sd-boot-cleanup");
            let path = format!("usr/share/bootloader/{hook}");
            let system = image(&[("etc/os-release", &os), (&path, script)]);
            let (rel, url) = os_tar(tmp.path(), "20261101", &system, true);
            let (_, update_dir, result) = stage(&tmp, &rel, &url, CURRENT);
            assert!(result.unwrap_err().contains("SD card's boot files"), "{script}");
            assert!(!update_dir.exists(), "no approval or tar for the initramfs");
        }
    }

    #[test]
    fn bootloader_check_allows_safe_sd_boot_maintenance() {
        let script = r#"
# rm -rf /flash/boot
echo "Checking $BOOT_ROOT/EFI"
rm -f "$BOOT_ROOT/boot/obsolete.cfg" /flash/boot.log
cp "${SYSTEM_ROOT}/boot/new.cfg" "$BOOT_ROOT/boot/new.cfg"
"#;
        assert!(bootloader_check(Some(script), None, false).is_ok());
    }

    #[test]
    fn staging_an_os_update_replaces_the_waiting_one_and_cleans_up() {
        let tmp = TempDir::new("stage-ok");
        let (rel, url) = os_tar(tmp.path(), "20261101", &good_system("20261101"), true);
        let update_dir = tmp.path().join("storage-update");
        std::fs::create_dir_all(&update_dir).unwrap();
        std::fs::write(update_dir.join("ROCKNIX-old.tar"), "old").unwrap();
        std::fs::write(update_dir.join("notes.txt"), "keep").unwrap();
        let (staging, update_dir, result) = stage(&tmp, &rel, &url, CURRENT);
        assert_eq!(result.unwrap(), None, "nothing missing, no note");
        let name = rel.url.clone();
        assert_eq!(staged_os_in(&update_dir).unwrap(), update_dir.join(&name));
        assert!(!update_dir.join("ROCKNIX-old.tar").exists(), "only one update waits");
        assert!(update_dir.join("notes.txt").exists(), "other files are not touched");
        assert!(!staging.join(&name).exists() && !staging.join("check").exists(), "nothing stays in staging");
        // The SD image's initramfs hook installs only what this names (deploy/image/test-hooks.sh reads the same line).
        let approval = std::fs::read_to_string(update_dir.join(OS_APPROVAL)).unwrap();
        assert_eq!(approval, format!("{}  {name}\n", rel.sha256));
        assert_eq!(approval, format!("{}  {name}\n", store::sha256_file(&update_dir.join(&name)).unwrap()), "the hash of the staged file itself");
        cancel_os_in(&update_dir);
        assert!(staged_os_in(&update_dir).is_none());
        assert!(!update_dir.join(OS_APPROVAL).exists(), "taking the update back takes its approval with it");
        assert!(update_dir.join("notes.txt").exists());
    }

    #[test]
    fn staging_refuses_a_version_that_differs_from_the_list() {
        let tmp = TempDir::new("stage-mismatch");
        let (mut rel, url) = os_tar(tmp.path(), "20261101", &good_system("20261101"), true);
        rel.version = "20261201".into();
        let update_dir = tmp.path().join("storage-update");
        std::fs::create_dir_all(&update_dir).unwrap();
        std::fs::write(update_dir.join("ROCKNIX-old.tar"), "old").unwrap();
        let (staging, update_dir, result) = stage(&tmp, &rel, &url, CURRENT);
        assert!(result.unwrap_err().contains("doesn't match its description"));
        assert!(update_dir.join("ROCKNIX-old.tar").exists(), "the waiting update stays");
        assert_eq!(std::fs::read_dir(&update_dir).unwrap().count(), 1);
        assert!(!staging.join(&rel.url).exists(), "the download is removed");
    }

    #[test]
    fn staging_keeps_the_waiting_update_when_the_new_one_fails_the_checks() {
        let tmp = TempDir::new("stage-check-fails");
        let system = image(&[("etc/os-release", &os_release("20261101", "SM8550", "aarch64"))]);
        let (rel, url) = os_tar(tmp.path(), "20261101", &system, true);
        let update_dir = tmp.path().join("storage-update");
        std::fs::create_dir_all(&update_dir).unwrap();
        std::fs::write(update_dir.join("ROCKNIX-old.tar"), "old").unwrap();
        let (staging, update_dir, result) = stage(&tmp, &rel, &url, CURRENT);
        assert!(result.unwrap_err().contains("different device"));
        assert!(update_dir.join("ROCKNIX-old.tar").exists());
        assert_eq!(std::fs::read_dir(&update_dir).unwrap().count(), 1, "the refused tar never reaches the initramfs");
        assert!(!staging.join(&rel.url).exists());
    }

    #[test]
    fn staging_refuses_a_damaged_download_and_odd_file_names() {
        let tmp = TempDir::new("stage-damaged");
        let (mut rel, url) = os_tar(tmp.path(), "20261101", &good_system("20261101"), true);
        rel.sha256 = "0".repeat(64);
        let (_, update_dir, result) = stage(&tmp, &rel, &url, CURRENT);
        assert!(result.unwrap_err().contains("failed verification"));
        assert!(staged_os_in(&update_dir).is_none());
        for name in ["update.tar.gz", "a..b.tar", "update"] {
            let rel = Release {
                version: "1".into(),
                url: format!("https://h/{name}"),
                mirrors: Vec::new(),
                preferred_sources: Vec::new(),
                sha256: "0".repeat(64),
                size: 1,
                notes: String::new(),
            };
            let (_, update_dir, result) = stage(&tmp, &rel, &url, CURRENT);
            assert!(result.unwrap_err().contains("unexpected file name"), "{name}");
            assert!(staged_os_in(&update_dir).is_none());
        }
    }

    #[test]
    fn staged_and_cancel_only_touch_tar_files() {
        let tmp = TempDir::new("staged");
        let dir = tmp.path().join("u");
        assert!(staged_os_in(&dir).is_none(), "no directory, nothing waiting");
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("readme.txt"), "x").unwrap();
        assert!(staged_os_in(&dir).is_none());
        std::fs::write(dir.join("a.tar"), "x").unwrap();
        std::fs::write(dir.join("b.tar"), "x").unwrap();
        assert!(staged_os_in(&dir).is_some());
        cancel_os_in(&dir);
        assert!(staged_os_in(&dir).is_none());
        assert!(dir.join("readme.txt").exists());
    }

    #[test]
    fn the_squashfs_is_read_through_the_tool() {
        let tmp = TempDir::new("squashfs-helpers");
        let unsquashfs = script(tmp.path(), "unsquashfs", FAKE_UNSQUASHFS);
        let img = tmp.path().join("SYSTEM");
        std::fs::write(&img, format!("{}LINK etc/os-release ../usr/lib/os-release\n", image(&[("usr/lib/os-release", "OS_VERSION=\"1\""), ("usr/bin/updateabl", "x")]))).unwrap();
        let sys = os_compat::Squashfs::open(&unsquashfs, &img).unwrap();
        assert_eq!(read_text(&sys, "etc/os-release").as_deref().map(str::trim), Some("OS_VERSION=\"1\""), "through the link");
        assert_eq!(read_text(&sys, "etc/missing"), None);
        assert_eq!(sys.entry("usr/bin/updateabl"), Some(os_compat::Entry::File));
        assert_eq!(sys.entry("usr/bin/other"), None);
        assert!(os_compat::Squashfs::open(&unsquashfs, &tmp.path().join("nope")).is_err());
    }

    #[test]
    fn rollback_note_is_reported_once() {
        let tmp = TempDir::new("rollback-note");
        assert_eq!(take_rollback_note(tmp.path()), None);
        std::fs::write(tmp.path().join("rolled-back"), "0.2.1\n").unwrap();
        assert_eq!(take_rollback_note(tmp.path()).as_deref(), Some("0.2.1"));
        assert!(!tmp.path().join("rolled-back").exists());
        assert_eq!(take_rollback_note(tmp.path()), None);
    }

    #[test]
    fn ram_boot_is_recognised_by_nodtbo_on_the_command_line() {
        assert!(cmdline_has_nodtbo("quiet nodtbo boot=LABEL=x"));
        assert!(!cmdline_has_nodtbo("quiet boot=LABEL=x"));
        assert!(!cmdline_has_nodtbo("quiet nodtbo2 xnodtbo"), "whole words only");
        assert!(!cmdline_has_nodtbo(""));
        // The real thing reads /proc/cmdline; on a computer without one that is "not from RAM".
        let direct = std::fs::read_to_string("/proc/cmdline").is_ok_and(|c| cmdline_has_nodtbo(&c));
        assert_eq!(booted_from_ram(), direct);
    }

    #[test]
    fn os_version_is_read_from_etc_os_release() {
        let direct = std::fs::read_to_string("/etc/os-release").ok().and_then(|t| os_release_field(&t, "OS_VERSION"));
        assert_eq!(os_version(), direct);
    }

    #[test]
    fn stage_os_refuses_an_odd_file_name_before_touching_anything() {
        let rel = Release {
            version: "1".into(),
            url: "https://h/system.zip".into(),
            mirrors: Vec::new(),
            preferred_sources: Vec::new(),
            sha256: "0".repeat(64),
            size: 1,
            notes: String::new(),
        };
        let err = stage_os(&rel, "https://h/update.json", &Cancel::new(), &|_| {}).unwrap_err();
        assert!(err.contains("unexpected file name"), "{err}");
    }

    #[test]
    fn read_small_stops_at_the_limit() {
        let tmp = TempDir::new("read-small");
        let file = tmp.path().join("f.txt");
        std::fs::write(&file, "0123456789").unwrap();
        assert_eq!(read_small(&file, 4).as_deref(), Some("0123"));
        assert_eq!(read_small(&file, 100).as_deref(), Some("0123456789"));
        assert_eq!(read_small(&tmp.path().join("missing"), 4), None);
    }

    #[test]
    fn ensure_layout_moves_a_flat_install_aside_once() {
        let tmp = TempDir::new("layout");
        let root = tmp.path();
        std::fs::write(root.join("pocket-ui"), "ui").unwrap();
        std::fs::write(root.join("pocket-core"), "core").unwrap();
        ensure_layout(root).unwrap();
        let dir = format!("releases/{}-local", app_version());
        assert_eq!(link_target(&root.join("current")).as_deref(), Some(dir.as_str()));
        assert_eq!(link_target(&root.join("pocket-ui")).as_deref(), Some("current/pocket-ui"));
        assert_eq!(std::fs::read_to_string(root.join(&dir).join("pocket-core")).unwrap(), "core");
        assert_eq!(std::fs::read_to_string(root.join("pocket-ui")).unwrap(), "ui", "through the link");
        // A second call changes nothing.
        ensure_layout(root).unwrap();
        assert_eq!(link_target(&root.join("current")).as_deref(), Some(dir.as_str()));
    }

    #[test]
    fn prune_keeps_current_previous_known_good_and_hidden_work_dirs() {
        let tmp = TempDir::new("prune");
        let root = tmp.path();
        for d in ["0.9.0", "1.0.0", "2.0.0", "3.0.0", ".staging-4.0.0"] {
            std::fs::create_dir_all(root.join("releases").join(d)).unwrap();
        }
        link("releases/3.0.0", &root.join("current")).unwrap();
        link("releases/2.0.0", &root.join("previous")).unwrap();
        link("releases/0.9.0", &root.join("known-good")).unwrap();
        prune(root);
        assert!(!root.join("releases/1.0.0").exists());
        assert!(root.join("releases/0.9.0").exists(), "the launcher's way back when a version keeps crashing");
        assert!(root.join("releases/2.0.0").exists() && root.join("releases/3.0.0").exists());
        assert!(root.join("releases/.staging-4.0.0").exists(), "a download in progress isn't ours to delete");
    }

    #[test]
    fn leftovers_of_other_versions_go_when_an_install_starts() {
        let tmp = TempDir::new("leftovers");
        let releases = tmp.path().join("releases");
        for d in [".staging-4.0.0", ".staging-5.0.0", "3.0.0"] {
            std::fs::create_dir_all(releases.join(d)).unwrap();
        }
        for f in [".download-4.0.0.tar.gz", ".download-5.0.0.tar.gz"] {
            std::fs::write(releases.join(f), b"partial").unwrap();
        }
        clear_leftovers(&releases, "5.0.0");
        assert!(!releases.join(".staging-4.0.0").exists() && !releases.join(".download-4.0.0.tar.gz").exists(), "an abandoned version");
        assert!(releases.join(".download-5.0.0.tar.gz").exists(), "the download being resumed stays");
        assert!(!releases.join(".staging-5.0.0").exists(), "a half unpacked folder is never reused");
        assert!(releases.join("3.0.0").exists(), "installed versions are prune's business");
    }

    #[test]
    fn a_release_that_fails_to_unpack_leaves_no_staging_folder() {
        let dir = TempDir::new("unpack-fail");
        let root = dir.path().join("root");
        std::fs::create_dir_all(&root).unwrap();
        let (mut rel, url) = fake_release(dir.path(), "9.3.0", true);
        let tar = dir.path().join("pocket-ui-9.3.0.tar.gz");
        std::fs::write(&tar, b"this is not a tar.gz").unwrap();
        let data = std::fs::read(&tar).unwrap();
        rel.sha256 = store::sha256_hex(&data);
        rel.size = data.len() as u64;
        assert!(install_app(&rel, &url, &root, &Cancel::new(), &|_| {}).is_err());
        let left: Vec<_> = std::fs::read_dir(root.join("releases")).unwrap().flatten().map(|e| e.file_name()).filter(|n| n.to_string_lossy().starts_with('.')).collect();
        assert!(left.is_empty(), "left behind: {left:?}");
    }

    #[test]
    fn app_version_looks_like_a_version() {
        assert!(app_version().chars().next().is_some_and(|c| c.is_ascii_digit()), "{}", app_version());
        assert_eq!(app_version(), option_env!("POCKETUI_VERSION").unwrap_or(env!("CARGO_PKG_VERSION")));
    }

    #[test]
    fn staged_os_looks_in_the_initramfs_directory() {
        assert_eq!(staged_os(), staged_os_in(Path::new(OS_UPDATE_DIR)));
    }

    #[test]
    fn manifest_is_fetched_with_its_signature_and_timeouts() {
        let tmp = TempDir::new("fetch");
        let key = SigningKey::from_bytes(&[3u8; 32]);
        let json = br#"{"format":1,"app":{"version":"0.2.0","url":"a.tar.gz","sha256":"00","size":1}}"#;
        let sig = base64::engine::general_purpose::STANDARD.encode(key.sign(json).to_bytes());
        std::fs::write(tmp.path().join("update.json"), json).unwrap();
        std::fs::write(tmp.path().join("update.json.sig"), &sig).unwrap();
        let log = tmp.path().join("args.log");
        // Serves the files by URL and logs what curl was asked.
        let body = format!(
            "for last; do :; done\necho \"$@\" >> {log}\ncase \"$last\" in *.sig) cat {dir}/update.json.sig ;; *) cat {dir}/update.json ;; esac",
            log = log.display(),
            dir = tmp.path().display()
        );
        let curl = script(tmp.path(), "curl", &body);
        let tools = Tools { curl: &curl, unsquashfs: "unsquashfs", ..TOOLS };
        let url = "https://h/stable/update.json";
        let m = fetch_manifest_with(&tools, url, &key.verifying_key().to_bytes()).unwrap();
        assert_eq!(m.app.unwrap().version, "0.2.0");
        let asked = std::fs::read_to_string(&log).unwrap();
        assert_eq!(asked.lines().count(), 2, "the list and its signature: {asked}");
        assert!(asked.lines().next().unwrap().ends_with(url) && asked.lines().nth(1).unwrap().ends_with("update.json.sig"), "{asked}");
        assert!(asked.lines().all(|l| l.contains("--max-time 60") && l.contains("--connect-timeout 15")), "{asked}");
        // The bytes come through unchanged.
        assert_eq!(fetch(&tools, url).unwrap(), json.to_vec());
        // Another key: refused. No server: "Couldn't reach".
        let other = SigningKey::from_bytes(&[4u8; 32]).verifying_key().to_bytes();
        assert!(fetch_manifest_with(&tools, url, &other).unwrap_err().contains("isn't signed by us"));
        let down = script(tmp.path(), "curl", "exit 6");
        let tools = Tools { curl: &down, unsquashfs: "unsquashfs", ..TOOLS };
        assert!(fetch_manifest_with(&tools, url, &key.verifying_key().to_bytes()).unwrap_err().contains("Couldn't reach"));
        assert!(fetch(&tools, url).is_err());
    }

    #[test]
    fn beta_channel_verifies_ed25519_signatures_and_chooses_newer_offer_across_feeds() {
        let tmp = TempDir::new("beta-channel-feeds");
        let our_key = SigningKey::from_bytes(&[7u8; 32]);
        let wrong_key = SigningKey::from_bytes(&[8u8; 32]);
        let pub_key = our_key.verifying_key().to_bytes();

        let write_feed = |dir: &Path, version: &str, signer: Option<&SigningKey>| -> String {
            std::fs::create_dir_all(dir).unwrap();
            let json = format!(
                r#"{{"format":1,"app":{{"version":"{version}","url":"pocket-ui-{version}.tar.gz","sha256":"{}","size":42}}}}"#,
                "a".repeat(64)
            );
            std::fs::write(dir.join("update.json"), &json).unwrap();
            let sig_path = dir.join("update.json.sig");
            if let Some(k) = signer {
                let sig = base64::engine::general_purpose::STANDARD.encode(k.sign(json.as_bytes()).to_bytes());
                std::fs::write(&sig_path, sig).unwrap();
            } else {
                let _ = std::fs::remove_file(&sig_path);
            }
            format!("file://{}/update.json", dir.display())
        };

        let stable_dir = tmp.path().join("stable");
        let beta_dir = tmp.path().join("beta");
        let stable_url = write_feed(&stable_dir, "0.11.0", Some(&our_key));
        let beta_url = write_feed(&beta_dir, "0.12.0-beta.1", Some(&our_key));

        // 1. Stable ignores Beta completely (never even asks beta_url).
        let mut seen = Vec::new();
        let (m, src) = fetch_channel(UpdateChannel::Stable, &stable_url, Some(&beta_url), |u| {
            seen.push(u.to_string());
            fetch_manifest_with(&TOOLS, u, &pub_key)
        })
        .unwrap();
        assert_eq!(seen, vec![stable_url.clone()]);
        assert_eq!(m.app.unwrap().version, "0.11.0");
        assert_eq!(src, stable_url);

        // 2. Beta picks the signed newer pre-release and remembers beta_url as its source for relative downloads.
        let (m, src) = fetch_channel(UpdateChannel::Beta, &stable_url, Some(&beta_url), |u| {
            fetch_manifest_with(&TOOLS, u, &pub_key)
        })
        .unwrap();
        let app = m.app.unwrap();
        assert_eq!(app.version, "0.12.0-beta.1");
        assert_eq!(src, beta_url);
        assert_eq!(app.download_urls(&src), vec![format!("file://{}/pocket-ui-0.12.0-beta.1.tar.gz", beta_dir.display())]);

        // 3. Beta upgrades from beta.1 to rc.2.
        write_feed(&beta_dir, "0.12.0-rc.2", Some(&our_key));
        let (m, src) = fetch_channel(UpdateChannel::Beta, &stable_url, Some(&beta_url), |u| {
            fetch_manifest_with(&TOOLS, u, &pub_key)
        })
        .unwrap();
        assert_eq!(m.app.unwrap().version, "0.12.0-rc.2");
        assert_eq!(src, beta_url);

        // 4. Once final Stable 0.12.0 ships, Beta automatically returns to Stable over 0.12.0-rc.2.
        write_feed(&stable_dir, "0.12.0", Some(&our_key));
        let (m, src) = fetch_channel(UpdateChannel::Beta, &stable_url, Some(&beta_url), |u| {
            fetch_manifest_with(&TOOLS, u, &pub_key)
        })
        .unwrap();
        assert_eq!(m.app.unwrap().version, "0.12.0");
        assert_eq!(src, stable_url);

        // 5. Invalid signature on Beta is rejected (fail closed) even when Beta claims a huge version.
        write_feed(&beta_dir, "99.0.0-beta.1", Some(&wrong_key));
        let err = fetch_channel(UpdateChannel::Beta, &stable_url, Some(&beta_url), |u| {
            fetch_manifest_with(&TOOLS, u, &pub_key)
        })
        .unwrap_err();
        assert!(err.contains("isn't signed by us"), "{err}");

        // 6. Stable is still unaffected even while Beta has an invalid signature.
        let (m, src) = fetch_channel(UpdateChannel::Stable, &stable_url, Some(&beta_url), |u| {
            fetch_manifest_with(&TOOLS, u, &pub_key)
        })
        .unwrap();
        assert_eq!(m.app.unwrap().version, "0.12.0");
        assert_eq!(src, stable_url);

        // 7. Missing Beta feed (HTTP 404 / not published yet) falls back cleanly to signed Stable.
        let missing_beta = format!("file://{}/missing/update.json", tmp.path().display());
        let (m, src) = fetch_channel(UpdateChannel::Beta, &stable_url, Some(&missing_beta), |u| {
            fetch_manifest_with(&TOOLS, u, &pub_key)
        })
        .unwrap();
        assert_eq!(m.app.unwrap().version, "0.12.0");
        assert_eq!(src, stable_url);

        // 8. Present Beta update.json with HTTP 404 on update.json.sig fails closed as unsigned.
        let unsigned_curl = script(
            tmp.path(),
            "curl-unsigned",
            &format!(
                "for last; do :; done\ncase \"$last\" in \
                 https://h/stable/update.json) cat {s}/update.json ;; \
                 https://h/stable/update.json.sig) cat {s}/update.json.sig ;; \
                 https://h/beta/update.json) cat {b}/update.json ;; \
                 https://h/beta/update.json.sig) exit 22 ;; \
                 *) exit 22 ;; esac",
                s = stable_dir.display(),
                b = beta_dir.display(),
            ),
        );
        let unsigned_tools = Tools { curl: &unsigned_curl, unsquashfs: "unsquashfs", ..TOOLS };
        let err = fetch_channel(UpdateChannel::Beta, "https://h/stable/update.json", Some("https://h/beta/update.json"), |u| {
            fetch_manifest_with(&unsigned_tools, u, &pub_key)
        })
        .unwrap_err();
        assert!(err.contains("isn't signed by us"), "missing .sig must fail closed: {err}");

        // 9. Signed manifest with unknown format (e.g. format: 99) is refused on ROCKNIX & Brick and fails closed in Beta.
        let bad_fmt_dir = tmp.path().join("bad-format");
        std::fs::create_dir_all(&bad_fmt_dir).unwrap();
        let bad_json = format!(
            r#"{{"format":99,"app":{{"version":"99.0.0-beta.1","url":"pocket-ui-99.0.0-beta.1.tar.gz","sha256":"{}","size":42}}}}"#,
            "a".repeat(64)
        );
        std::fs::write(bad_fmt_dir.join("beta-update.json"), &bad_json).unwrap();
        let bad_sig = base64::engine::general_purpose::STANDARD.encode(our_key.sign(bad_json.as_bytes()).to_bytes());
        std::fs::write(bad_fmt_dir.join("beta-update.json.sig"), bad_sig).unwrap();
        let bad_url = format!("file://{}/beta-update.json", bad_fmt_dir.display());
        let err = fetch_manifest_with(&TOOLS, &bad_url, &pub_key).unwrap_err();
        assert!(err.contains("unsupported format 99"), "unknown format must be rejected: {err}");
        let err = fetch_channel(UpdateChannel::Beta, &stable_url, Some(&bad_url), |u| {
            fetch_manifest_with(&TOOLS, u, &pub_key)
        })
        .unwrap_err();
        assert!(err.contains("unsupported format 99"), "beta unknown format must fail closed: {err}");
    }

    #[test]
    fn install_refuses_a_release_that_lacks_one_of_the_programs() {
        let tmp = TempDir::new("missing-bin");
        let root = tmp.path().join("root");
        std::fs::create_dir_all(&root).unwrap();
        for (n, missing) in ["pocket-core", "pocket-ui"].into_iter().enumerate() {
            let version = format!("1.0.{n}");
            let present = if missing == "pocket-core" { "pocket-ui" } else { "pocket-core" };
            let src = tmp.path().join(format!("src-{present}"));
            std::fs::create_dir_all(&src).unwrap();
            std::fs::write(src.join(present), "#!/bin/sh\necho x\n").unwrap();
            let tar = tmp.path().join(format!("pocket-ui-{version}.tar.gz"));
            assert!(Command::new("tar")
                .arg("-czf")
                .arg(&tar)
                .arg("-C")
                .arg(&src)
                .arg(present)
                .status()
                .unwrap()
                .success());
            let data = std::fs::read(&tar).unwrap();
            let url = format!("pocket-ui-{version}.tar.gz");
            let rel = Release {
                version: version.clone(),
                url,
                mirrors: Vec::new(),
                preferred_sources: Vec::new(),
                sha256: store::sha256_hex(&data),
                size: data.len() as u64,
                notes: String::new(),
            };
            let manifest = format!("file://{}/update.json", tmp.path().display());
            let err = install_app(&rel, &manifest, &root, &Cancel::new(), &|_| {}).unwrap_err();
            assert!(err.contains(&format!("missing {missing}")), "{err}");
            assert!(!root.join("update-pending").exists() && !root.join(format!("releases/{version}")).exists());
        }
    }

    #[test]
    fn a_download_as_large_as_announced_may_still_be_running() {
        let tmp = TempDir::new("exact-size");
        // curl has written exactly the announced size and takes a moment to finish.
        let curl = fake_curl(tmp.path(), "head -c 1000 /dev/zero > \"$out\"\nsleep 1");
        let tools = Tools { curl: &curl, unsquashfs: "unsquashfs", ..TOOLS };
        let dest = tmp.path().join("f");
        download(&tools, "https://h/f", &dest, 1000, &Cancel::new(), &|_| {}).unwrap();
        assert_eq!(std::fs::metadata(&dest).unwrap().len(), 1000);
        // Without a known size (0) there is no limit to enforce.
        let curl = fake_curl(tmp.path(), "head -c 5000 /dev/zero > \"$out\"\nsleep 1");
        let tools = Tools { curl: &curl, unsquashfs: "unsquashfs", ..TOOLS };
        download(&tools, "https://h/f", &dest, 0, &Cancel::new(), &|_| {}).unwrap();
        assert_eq!(std::fs::metadata(&dest).unwrap().len(), 5000);
    }

    #[test]
    fn download_checked_decides_what_to_do_with_a_file_that_is_already_there() {
        let tmp = TempDir::new("stale");
        let data = b"0123456789";
        let rel = Release {
            version: "1".into(),
            url: "f".into(),
            mirrors: Vec::new(),
            preferred_sources: Vec::new(),
            sha256: store::sha256_hex(data),
            size: 10,
            notes: String::new(),
        };
        let dest = tmp.path().join("f");
        let have_log = tmp.path().join("have");
        // Logs how many bytes were there when curl started (each start a line); exits 33 like a server that can't resume.
        let body = format!("{{ wc -c < \"$out\" 2>/dev/null || echo 0; }} | tr -d ' ' >> {}\nexit 33", have_log.display());
        let curl = fake_curl(tmp.path(), &body);
        let tools = Tools {
            curl: &curl,
            unsquashfs: "unsquashfs",
            ..TOOLS
        };
        let run = |content: Option<&str>| {
            let _ = std::fs::remove_file(&dest);
            let _ = std::fs::remove_file(&have_log);
            if let Some(c) = content {
                std::fs::write(&dest, c).unwrap();
            }
            let r = download_checked(&tools, &rel, "file:///x/update.json", &dest, &Cancel::new(), &|_| {});
            (r, std::fs::read_to_string(&have_log).unwrap_or_default().lines().next().unwrap_or_default().trim().to_string())
        };
        // Already complete: kept, curl is asked to resume from 10.
        let (r, have) = run(Some("0123456789"));
        assert!(r.is_ok(), "{r:?}");
        assert_eq!(have, "10");
        // A partial file is kept for curl to continue (and, short after all, tried once more from nothing).
        let (r, have) = run(Some("0123"));
        assert!(r.is_err(), "still short: {r:?}");
        assert_eq!(have, "4");
        assert_eq!(std::fs::read_to_string(&have_log).unwrap().lines().collect::<Vec<_>>(), ["4", "0"]);
        // Too big to be a start of this file: curl begins from nothing.
        let (_, have) = run(Some("0123456789abc"));
        assert!(have.is_empty() || have == "0", "{have:?}");
        // Nothing there yet.
        let (_, have) = run(None);
        assert!(have.is_empty() || have == "0", "{have:?}");
    }
}

#[cfg(all(test, feature = "brick"))]
mod brick_card_tests {
    use super::brick::install_brick_with;
    use super::*;
    use crate::testutil::{write_executable, TestDir};
    use base64::Engine;
    use ed25519_dalek::{Signer, SigningKey};

    /// A program folder of version `version` whose programs print `reported` (None: they fail), packed as a .tar.gz in `dir`.
    fn app_tarball(dir: &Path, version: &str, reported: Option<&str>, start: &str) -> (Release, PathBuf) {
        let src = dir.join(format!("app-src-{version}"));
        let _ = std::fs::remove_dir_all(&src);
        for d in ["bin", "msg", "cores"] {
            std::fs::create_dir_all(src.join(d)).unwrap();
        }
        for bin in ["pocket-ui", "pocket-core"] {
            let body = reported.map_or_else(|| "#!/bin/sh\nexit 1\n".to_string(), |v| format!("#!/bin/sh\necho {bin} {v}\n"));
            write_executable(&src.join("bin").join(bin), body);
        }
        for bin in ["pocket-fb", "brick-hw"] {
            write_executable(&src.join("bin").join(bin), "#!/bin/sh\nexit 0\n");
        }
        write_executable(&src.join("start.sh"), start);
        std::fs::write(src.join("RELEASE"), format!("{version}\n")).unwrap();
        std::fs::write(src.join("msg/starting.png"), b"png").unwrap();
        std::fs::write(src.join("cores/gpsp_libretro.so"), vec![7u8; 50_000]).unwrap();
        let tar = dir.join(format!("brick-{version}.tar.gz"));
        assert!(Command::new("tar").arg("-czf").arg(&tar).arg("-C").arg(&src).arg(".").status().unwrap().success());
        let data = std::fs::read(&tar).unwrap();
        let rel = Release { version: version.into(), url: format!("brick-{version}.tar.gz"), preferred_sources: Vec::new(), mirrors: Vec::new(), sha256: store::sha256_hex(&data), size: data.len() as u64, notes: String::new() };
        (rel, tar)
    }

    const START: &str = "#!/bin/sh\nexit 0\n";

    /// A card with version 1 running, a game with its cover, a save state, settings and a Tailscale login.
    fn card(dir: &Path) -> PathBuf {
        let root = dir.join("card");
        let p = root.join("pocket-ui");
        for d in ["app/bin", "storage/.config/pocket-ui", "storage/.cache/tailscale", "storage/pocket-ui"] {
            std::fs::create_dir_all(p.join(d)).unwrap();
        }
        std::fs::write(p.join("app/RELEASE"), "1\n").unwrap();
        std::fs::write(p.join("app/start.sh"), START).unwrap();
        std::fs::write(p.join("app/bin/pocket-ui"), "old").unwrap();
        std::fs::write(p.join("storage/.config/pocket-ui/settings.json"), "{\"theme\":\"neon\"}").unwrap();
        std::fs::write(p.join("storage/.cache/tailscale/tailscaled.state"), "login").unwrap();
        std::fs::write(p.join("authorized_keys"), "ssh-ed25519 AAAA test").unwrap();
        for (f, data) in [("Roms/gba/F-Zero.gba", "rom"), ("Roms/gba/.media/F-Zero.png", "cover"), ("Roms/gba/F-Zero.srm", "save"), ("Saves/savestates/gba/F-Zero.state1", "state")] {
            std::fs::create_dir_all(root.join(f).parent().unwrap()).unwrap();
            std::fs::write(root.join(f), data).unwrap();
        }
        p
    }

    /// Every file of the card that is not the program, the update's work folder or the update's own mark, with its content.
    fn players_files(p: &Path) -> Vec<(String, Vec<u8>)> {
        fn walk(dir: &Path, base: &Path, out: &mut Vec<(String, Vec<u8>)>) {
            for e in std::fs::read_dir(dir).unwrap().flatten() {
                let rel = e.path().strip_prefix(base).unwrap().display().to_string();
                if rel.starts_with("pocket-ui/app") || rel.starts_with("pocket-ui/.update") || rel == "pocket-ui/start.sh" || rel.ends_with("update-pending") {
                    continue;
                }
                if e.path().is_dir() {
                    walk(&e.path(), base, out);
                } else {
                    out.push((rel, std::fs::read(e.path()).unwrap()));
                }
            }
        }
        let mut out = Vec::new();
        walk(p.parent().unwrap(), p.parent().unwrap(), &mut out);
        out.sort();
        out
    }

    fn release_of(p: &Path, dir: &str) -> String {
        std::fs::read_to_string(p.join(dir).join("RELEASE")).unwrap_or_default().trim().to_string()
    }

    fn plenty(_: &Path) -> Option<u64> {
        Some(u64::MAX / 4)
    }

    fn install(rel: &Release, channel: &Path, p: &Path) -> Result<(), String> {
        let url = format!("file://{}/update.json", channel.display());
        install_brick_with(&TOOLS, rel, &url, p, &Cancel::new(), &|_| {}, &plenty, &crate::untar::unpack_file_skipping)
    }

    #[test]
    fn two_app_updates_keep_legacy_cheats_available_offline() {
        let dir = TestDir::new("brick-update-cheats-preserved");
        let p = card(&dir);
        let bytes = crate::cheat_pack::build(&[("Nintendo - Game Boy", vec![("Tetris.cht".into(), b"cheat0_code = \"01\"\n".to_vec())])]);
        std::fs::create_dir_all(p.join("app/cores")).unwrap();
        std::fs::write(p.join("app/cores/cht.pack"), &bytes).unwrap();
        for version in ["2", "3"] {
            let (rel, _) = app_tarball(&dir, version, Some(version), START);
            install(&rel, &dir, &p).unwrap();
            assert_eq!(release_of(&p, "app"), version);
            assert_eq!(std::fs::read(p.join("storage/pocket-ui/cheats/cht.pack")).unwrap(), bytes);
        }
        assert!(!p.join("app/cores/cht.pack").exists());
        assert!(!p.join("app.previous/cores/cht.pack").exists());
    }

    /// 0.4.0 on a card that came with the bundled cheat pack wrote 102 MB (0.3.2: 68): the update copied the 31 MB pack into
    /// `storage/`. Through a whole install the pack must stay the very same file, moved, never written again.
    #[test]
    fn an_app_update_moves_the_bundled_cheat_pack_instead_of_writing_it_again() {
        use std::os::unix::fs::MetadataExt;
        let dir = TestDir::new("brick-update-cheats-moved");
        let p = card(&dir);
        let bytes = crate::cheat_pack::build(&[("Nintendo - Game Boy", vec![("Tetris.cht".into(), b"cheat0_code = \"01\"\n".to_vec())])]);
        std::fs::create_dir_all(p.join("app/cores")).unwrap();
        std::fs::write(p.join("app/cores/cht.pack"), &bytes).unwrap();
        let inode = std::fs::metadata(p.join("app/cores/cht.pack")).unwrap().ino();
        let (rel, _) = app_tarball(&dir, "2", Some("2"), START);
        install(&rel, &dir, &p).unwrap();
        let saved = p.join("storage/pocket-ui/cheats/cht.pack");
        assert_eq!(std::fs::metadata(&saved).unwrap().ino(), inode);
        assert_eq!(std::fs::read(&saved).unwrap(), bytes);
    }

    #[test]
    fn downloading_the_app_does_not_write_or_clean_up_the_card() {
        let dir = TestDir::new("brick-network-card-separation");
        let p = card(&dir);
        std::fs::create_dir_all(p.join("app.new")).unwrap();
        std::fs::write(p.join("app.new/prior-attempt"), b"keep until downloads finish").unwrap();
        let (rel, _) = app_tarball(&dir, "2", Some("2"), START);
        let checks = std::cell::Cell::new(0);
        let progress = |_| {
            checks.set(checks.get() + 1);
            assert_eq!(release_of(&p, "app"), "1");
            assert_eq!(std::fs::read(p.join("app.new/prior-attempt")).unwrap(), b"keep until downloads finish");
            assert!(!p.join(".update").exists());
        };
        let unpack = |archive: &Path, into: &Path, limit, skip: &dyn Fn(&str) -> bool, read: &dyn Fn(u64)| {
            assert!(archive.starts_with("/tmp") && !archive.starts_with(&p), "network output stays off the card");
            crate::untar::unpack_file_skipping(archive, into, limit, skip, read)
        };
        let url = format!("file://{}/update.json", dir.display());
        install_brick_with(&TOOLS, &rel, &url, &p, &Cancel::new(), &progress, &plenty, &unpack).unwrap();
        assert!(checks.get() > 0);
        assert_eq!(release_of(&p, "app"), "2");
    }

    #[test]
    fn retry_with_unfinished_recovery_preserves_the_only_remaining_assets() {
        for marker in ["app/.asset-moves", "app/.restore-assets", "app.previous/.restore-assets"] {
            let dir = TestDir::new("brick-retry-recovery");
            let p = card(&dir);
            std::fs::create_dir_all(p.join(marker).parent().unwrap()).unwrap();
            std::fs::write(p.join(marker), "cores/only.so\n").unwrap();
            std::fs::create_dir_all(p.join("app.new/cores")).unwrap();
            std::fs::write(p.join("app.new/cores/only.so"), b"irreplaceable core").unwrap();
            let (rel, _) = app_tarball(&dir, "2", Some("2"), START);
            assert!(install(&rel, &dir, &p).unwrap_err().contains("Restart"));
            assert_eq!(std::fs::read(p.join("app.new/cores/only.so")).unwrap(), b"irreplaceable core");
            assert!(p.join(marker).exists());
            assert!(!p.join(".update").exists());
        }
    }

    #[test]
    fn an_update_replaces_the_program_folder_keeps_the_previous_and_leaves_the_players_files() {
        let dir = TestDir::new("brick-update-ok");
        let p = card(&dir);
        let before = players_files(&p);
        let (rel, _) = app_tarball(&dir, "2", Some("2"), START);
        install(&rel, &dir, &p).unwrap();
        assert_eq!((release_of(&p, "app"), release_of(&p, "app.previous")), ("2".into(), "1".into()));
        assert!(p.join("app/.ready").exists() && !p.join("app.new").exists());
        assert_eq!(std::fs::read_to_string(p.join("storage/pocket-ui/update-pending")).unwrap(), "2", "the new version has to confirm itself");
        assert_eq!(std::fs::metadata(p.join("app/cores/gpsp_libretro.so")).unwrap().len(), 50_000);
        assert_eq!(players_files(&p), before, "Roms, covers, saves, settings, Tailscale's login and the keys are as they were");
        assert!(std::fs::read_dir(p.join(".update")).unwrap().next().is_none(), "the download is gone after the switch");
        // The next update keeps only the one before it.
        let (rel3, _) = app_tarball(&dir, "3", Some("3"), START);
        install(&rel3, &dir, &p).unwrap();
        assert_eq!((release_of(&p, "app"), release_of(&p, "app.previous")), ("3".into(), "2".into()));
    }

    #[test]
    fn a_list_with_a_wrong_signature_changes_nothing() {
        let dir = TestDir::new("brick-update-sig");
        let p = card(&dir);
        let before = players_files(&p);
        let (rel, _) = app_tarball(&dir, "2", Some("2"), START);
        let json = serde_json::to_vec(&Manifest { format: 1, app: Some(rel), ..Default::default() }).unwrap();
        let ours = SigningKey::from_bytes(&[5u8; 32]);
        let other = SigningKey::from_bytes(&[6u8; 32]);
        let forged = base64::engine::general_purpose::STANDARD.encode(other.sign(&json).to_bytes());
        let err = parse_manifest(&json, &forged, &ours.verifying_key().to_bytes()).unwrap_err();
        assert!(err.contains("isn't signed by us"), "{err}");
        let mut changed = json.clone();
        changed[10] ^= 1;
        let good = base64::engine::general_purpose::STANDARD.encode(ours.sign(&json).to_bytes());
        assert!(parse_manifest(&changed, &good, &ours.verifying_key().to_bytes()).is_err(), "a changed list with a good signature of the old one");
        assert_eq!((release_of(&p, "app"), players_files(&p)), ("1".into(), before));
        assert!(!p.join("app.new").exists() && !p.join(".update").exists());
    }

    #[test]
    fn a_download_that_does_not_match_the_list_changes_nothing() {
        let dir = TestDir::new("brick-update-hash");
        let p = card(&dir);
        let (mut rel, _) = app_tarball(&dir, "2", Some("2"), START);
        rel.sha256 = "0".repeat(64);
        let err = install(&rel, &dir, &p).unwrap_err();
        assert!(err.contains("failed verification"), "{err}");
        assert_eq!(release_of(&p, "app"), "1");
        assert!(!p.join("app.new").exists() && !p.join("app.previous").exists());
    }

    /// The network goes away in the middle of the download (the server closes after part of the file): the card runs the old version,
    /// the part stays and the next try resumes it.
    #[test]
    fn network_loss_mid_download_keeps_the_old_version_and_the_next_try_resumes() {
        if Command::new("curl").arg("--version").output().is_err() {
            eprintln!("no curl on this machine: skipped");
            return;
        }
        use std::io::{BufRead, BufReader, Write};
        let dir = TestDir::new("brick-update-netloss");
        let p = card(&dir);
        let before = players_files(&p);
        let (rel, tar) = app_tarball(&dir, "2", Some("2"), START);
        let data = std::fs::read(&tar).unwrap();
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let base = format!("http://{}", listener.local_addr().unwrap());
        let ranges = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = ranges.clone();
        std::thread::spawn(move || {
            for (n, stream) in listener.incoming().enumerate() {
                let Ok(mut stream) = stream else { continue };
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let (mut line, mut from) = (String::new(), 0usize);
                while reader.read_line(&mut line).is_ok_and(|k| k > 0) && line != "\r\n" {
                    if let Some(r) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
                        from = r.trim().trim_end_matches('-').parse().unwrap_or(0);
                    }
                    line.clear();
                }
                seen.lock().unwrap().push(from);
                if n == 0 {
                    // Promises the whole file, sends 40 %, and the line goes dead.
                    let _ = stream.write_all(format!("HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", data.len()).as_bytes());
                    let _ = stream.write_all(&data[..data.len() * 2 / 5]);
                    continue;
                }
                let head = format!(
                    "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {from}-{}/{}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                    data.len() - 1,
                    data.len(),
                    data.len() - from
                );
                let _ = stream.write_all(head.as_bytes());
                let _ = stream.write_all(&data[from..]);
            }
        });
        let rel = Release { url: format!("{base}/brick-2.tar.gz"), ..rel };
        // The test server speaks plain http; no curl retries, so the first try fails as it would with Wi-Fi gone.
        let tools = Tools { protocols: "=http,file", redirects: "=http", ..TOOLS };
        let dead = install_brick_with(&tools, &rel, "https://unused/update.json", &p, &Cancel::new(), &|_| {}, &plenty, &|a, b, l, skip, read| {
            crate::untar::unpack_file_skipping(a, b, l, skip, read)
        });
        // curl itself retries (--retry 3) and resumes on the same server; a dead line for good is what the first answer
        // stands for. Either the install failed and the card is untouched, or curl's own retry already resumed.
        match dead {
            Err(e) => {
                assert!(e.contains("Download failed"), "{e}");
                assert_eq!(release_of(&p, "app"), "1", "the old version still runs");
                assert!(!p.join("app.new").exists() && !p.join("app.previous").exists());
                let part = std::fs::metadata(super::brick_io::download_path(&p, "2")).map_or(0, |m| m.len());
                assert!(part > 0 && part < data_len(&tar), "the part is kept for the next try ({part} bytes)");
                install_brick_with(&tools, &rel, "https://unused/update.json", &p, &Cancel::new(), &|_| {}, &plenty, &crate::untar::unpack_file_skipping).unwrap();
            }
            Ok(()) => {}
        }
        assert!(ranges.lock().unwrap().iter().any(|&from| from > 0), "the rest was asked for with a range, not from the start");
        assert_eq!(release_of(&p, "app"), "2");
        assert_eq!(players_files(&p), before);
    }

    fn data_len(tar: &Path) -> u64 {
        std::fs::metadata(tar).unwrap().len()
    }

    #[test]
    fn a_full_card_is_said_before_the_download_and_while_unpacking_and_changes_nothing() {
        let dir = TestDir::new("brick-update-full");
        let p = card(&dir);
        let before = players_files(&p);
        let (rel, _) = app_tarball(&dir, "2", Some("2"), START);
        let url = format!("file://{}/update.json", dir.display());
        // Before: the space check, nothing downloaded.
        let tiny = |_: &Path| Some(1_000_000u64);
        let err = install_brick_with(&TOOLS, &rel, &url, &p, &Cancel::new(), &|_| {}, &tiny, &crate::untar::unpack_file_skipping).unwrap_err();
        assert!(err.contains("too full") && err.contains("MB more") && err.contains("Nothing was changed"), "{err}");
        assert!(!p.join(".update/download-2.tar.gz").exists());
        // While unpacking (the card filled up meanwhile): half a folder is removed, the download stays for the next try.
        let full = |a: &Path, into: &Path, l: u64, skip: &dyn Fn(&str) -> bool, read: &dyn Fn(u64)| {
            crate::untar::unpack_file_skipping(a, into, l, skip, read)?;
            Err(crate::untar::Refused::Full)
        };
        let err = install_brick_with(&TOOLS, &rel, &url, &p, &Cancel::new(), &|_| {}, &plenty, &full).unwrap_err();
        assert!(err.contains("too full"), "{err}");
        assert!(!p.join("app.new").exists(), "no half folder");
        assert!(super::brick_io::download_path(&p, "2").exists(), "the download is kept in RAM");
        assert_eq!((release_of(&p, "app"), players_files(&p)), ("1".into(), before.clone()));
        assert!(!p.join("storage/pocket-ui/update-pending").exists());
        // Room again: it goes on from the kept download.
        install(&rel, &dir, &p).unwrap();
        assert_eq!(release_of(&p, "app"), "2");
        assert_eq!(players_files(&p), before);
    }

    #[test]
    fn a_bad_build_is_refused_before_anything_is_switched() {
        let dir = TestDir::new("brick-update-bad");
        let p = card(&dir);
        let before = players_files(&p);
        // Programs that do not run here, or that are another version.
        for (version, reported, why) in [("2", None, "doesn't start"), ("3", Some("33"), "doesn't start")] {
            let (rel, _) = app_tarball(&dir, version, reported, START);
            let err = install(&rel, &dir, &p).unwrap_err();
            assert!(err.contains(why), "{version}: {err}");
        }
        // A start script that is not valid sh.
        let (rel, _) = app_tarball(&dir, "4", Some("4"), "#!/bin/sh\nif then fi (\n");
        assert!(install(&rel, &dir, &p).unwrap_err().contains("start script"));
        // A folder without what the start scripts need.
        let (rel, tar) = app_tarball(&dir, "5", Some("5"), START);
        let src = dir.join("app-src-5");
        std::fs::remove_file(src.join("bin/pocket-fb")).unwrap();
        assert!(Command::new("tar").arg("-czf").arg(&tar).arg("-C").arg(&src).arg(".").status().unwrap().success());
        let data = std::fs::read(&tar).unwrap();
        let rel = Release { sha256: store::sha256_hex(&data), size: data.len() as u64, ..rel };
        assert!(install(&rel, &dir, &p).unwrap_err().contains("missing bin/pocket-fb"));
        // A list that says 6 for a folder that is 5 inside.
        let rel = Release { version: "6".into(), ..rel };
        let err = install(&rel, &dir, &p).unwrap_err();
        assert!(err.contains("missing") || err.contains("not version"), "{err}");
        assert_eq!((release_of(&p, "app"), players_files(&p)), ("1".into(), before));
        assert!(!p.join("app.new").exists() && !p.join("app.previous").exists() && !p.join("storage/pocket-ui/update-pending").exists());
    }

    #[test]
    fn the_tailnet_channel_goes_through_tailscales_proxy_and_says_so_when_it_cannot() {
        // A tailnet's MagicDNS names end in this; built here so that no tailnet name stands in the source.
        let tail = ["ts", "net"].join(".");
        let to = |u: &str| proxy_args(u, Some("http://127.0.0.1:1055")).iter().map(|a| a.to_string_lossy().into_owned()).collect::<Vec<_>>();
        assert_eq!(to(&format!("https://build-box.tail0000.{tail}/brick-updates/beta/update.json")), ["--proxy", "http://127.0.0.1:1055"]);
        assert_eq!(to(&format!("https://BUILD-BOX.TAIL0000.{}:443/x", tail.to_uppercase())), ["--proxy", "http://127.0.0.1:1055"]);
        assert!(to("https://pocketui.xyz/updates/stable/update.json").is_empty(), "the public channel goes as always");
        assert!(to(&format!("https://{tail}.example.com/u.json")).is_empty() && to("file:///storage/u.json").is_empty());
        let inside = format!("https://box.{tail}/u.json");
        assert!(proxy_args(&inside, None).is_empty() && proxy_args(&inside, Some("")).is_empty());
        assert!(unreachable(&inside, Some(60), "wifi").contains("over Tailscale"));
    }
    /// Every change in the folders it watches, in order: also one that is undone again before anyone could look.
    struct Journal {
        fd: std::os::fd::OwnedFd,
        dirs: std::collections::HashMap<i32, PathBuf>,
    }

    impl Journal {
        fn new() -> Journal {
            use std::os::fd::FromRawFd;
            // SAFETY: inotify_init1 takes flags only; the new descriptor is owned here.
            let raw = unsafe { libc::inotify_init1(libc::IN_NONBLOCK | libc::IN_CLOEXEC) };
            assert!(raw >= 0, "inotify: {}", std::io::Error::last_os_error());
            Journal { fd: unsafe { std::os::fd::OwnedFd::from_raw_fd(raw) }, dirs: Default::default() }
        }

        /// `dir` and every folder below it, except `skip`.
        fn watch(&mut self, dir: &Path, skip: Option<&Path>) {
            use std::os::{fd::AsRawFd, unix::ffi::OsStrExt};
            const CHANGES: u32 = libc::IN_CREATE | libc::IN_MODIFY | libc::IN_CLOSE_WRITE | libc::IN_ATTRIB | libc::IN_MOVED_FROM
                | libc::IN_MOVED_TO | libc::IN_DELETE | libc::IN_DELETE_SELF | libc::IN_MOVE_SELF;
            if skip == Some(dir) {
                return;
            }
            let path = std::ffi::CString::new(dir.as_os_str().as_bytes()).unwrap();
            // SAFETY: an open descriptor and a NUL-terminated path.
            let wd = unsafe { libc::inotify_add_watch(self.fd.as_raw_fd(), path.as_ptr(), CHANGES) };
            assert!(wd >= 0, "{}: {}", dir.display(), std::io::Error::last_os_error());
            self.dirs.insert(wd, dir.to_path_buf());
            for e in std::fs::read_dir(dir).unwrap().flatten().filter(|e| e.path().is_dir()) {
                self.watch(&e.path(), skip);
            }
        }

        /// Everything since the last call: the path and what happened to it.
        fn events(&self) -> Vec<(PathBuf, u32)> {
            use std::os::{fd::AsRawFd, unix::ffi::OsStrExt};
            let (mut out, mut buf) = (Vec::new(), vec![0u8; 64 << 10]);
            loop {
                // SAFETY: reads into a buffer of the given length.
                let n = unsafe { libc::read(self.fd.as_raw_fd(), buf.as_mut_ptr().cast(), buf.len()) };
                if n <= 0 {
                    assert_eq!(std::io::Error::last_os_error().kind(), std::io::ErrorKind::WouldBlock);
                    return out;
                }
                let mut rest = &buf[..n as usize];
                while !rest.is_empty() {
                    let word = |i: usize| u32::from_ne_bytes(rest[i * 4..i * 4 + 4].try_into().unwrap());
                    let (wd, mask, len) = (word(0) as i32, word(1), word(3) as usize);
                    assert_eq!(mask & libc::IN_Q_OVERFLOW, 0, "the journal lost events");
                    let name = rest[16..16 + len].split(|b| *b == 0).next().unwrap();
                    out.push((self.dirs[&wd].join(std::ffi::OsStr::from_bytes(name)), mask));
                    rest = &rest[16 + len..];
                }
            }
        }

        /// Makes and removes a file in each of `dirs` and names those the journal says nothing about.
        fn deaf(&self, dirs: &[&Path]) -> Vec<PathBuf> {
            for d in dirs {
                std::fs::write(d.join("probe"), b"x").unwrap();
                std::fs::remove_file(d.join("probe")).unwrap();
            }
            let events = self.events();
            let heard = |d: &Path, what| events.iter().any(|(p, mask)| *p == d.join("probe") && mask & what != 0);
            dirs.iter().filter(|d| !heard(d, libc::IN_CREATE) || !heard(d, libc::IN_DELETE)).map(|d| d.to_path_buf()).collect()
        }
    }

    #[test]
    fn the_journal_notices_a_folder_nobody_watches() {
        let dir = TestDir::new("journal");
        let p = card(&dir);
        let (root, app) = (p.parent().unwrap(), p.join("app"));
        let mut journal = Journal::new();
        journal.watch(root, None);
        assert!(journal.deaf(&[root, &app]).is_empty());
        let mut journal = Journal::new();
        journal.watch(root, Some(&app));
        assert_eq!(journal.deaf(&[root, &app]), [app.clone()]);
    }

    /// Path, kind, inode, size and content of everything below `root`.
    fn image(root: &Path) -> Vec<(PathBuf, bool, u64, u64, String)> {
        use std::os::unix::fs::MetadataExt;
        let (mut out, mut stack) = (Vec::new(), vec![root.to_path_buf()]);
        while let Some(path) = stack.pop() {
            let m = std::fs::symlink_metadata(&path).unwrap();
            if m.is_dir() {
                stack.extend(std::fs::read_dir(&path).unwrap().flatten().map(|e| e.path()));
            }
            let content = if m.is_file() { store::sha256_file(&path).unwrap() } else { String::new() };
            out.push((path, m.is_dir(), m.ino(), if m.is_dir() { 0 } else { m.len() }, content));
        }
        out.sort();
        out
    }

    /// Three changed parts, the last one missing on the server: the card must not be written at all, not even for a
    /// moment, and the next try asks for the parts again but not for the app. Every broken promise is named.
    fn a_late_part_is_missing(folder: super::brick::Folder) -> Vec<String> {
        use super::tests::{hit, HopServer, Reply, HTTP_TOOLS};
        let dir = TestDir::new("late-part");
        let p = card(&dir);
        let (root, app) = (p.parent().unwrap().to_path_buf(), p.join("app"));
        let marks = dir.join("marks");
        std::fs::create_dir(&marks).unwrap();
        let mark = |name: &str| std::fs::write(marks.join(name), b"").unwrap();
        // Outside the card, in memory on the device. Made here so that it is watched from the start.
        let downloads = super::brick_io::download_path(&p, "2").parent().unwrap().to_path_buf();
        {
            use std::os::unix::fs::DirBuilderExt;
            std::fs::DirBuilder::new().mode(0o700).create(&downloads).unwrap();
        }
        struct Remove(PathBuf);
        impl Drop for Remove {
            fn drop(&mut self) {
                let _ = std::fs::remove_dir_all(&self.0);
            }
        }
        let _remove = Remove(downloads.clone());

        let pack = |tar: &Path, from: &Path, what: &str| {
            assert!(Command::new("tar").arg("-czf").arg(tar).arg("-C").arg(from).arg(what).status().unwrap().success());
            std::fs::read(tar).unwrap()
        };
        let parts: Vec<(&str, Vec<u8>, Vec<u8>)> = ["cores/a.so", "cores/b.so", "cores/c.so"].into_iter().map(|path| {
            let (src, data) = (dir.join("parts"), path.repeat(3000).into_bytes());
            std::fs::create_dir_all(src.join("cores")).unwrap();
            std::fs::write(src.join(path), &data).unwrap();
            let packed = pack(&dir.join("part.tar.gz"), &src, path);
            (path, data, packed)
        }).collect();
        let (ready, at_404) = (Arc::new(AtomicBool::new(false)), Arc::new(std::sync::Mutex::new(None)));
        let mut archive = Vec::new();
        let server = HopServer::new(|base| {
            let (_, tar) = app_tarball(&dir, "2", Some("2"), START);
            let src = dir.join("app-src-2");
            std::fs::remove_dir_all(src.join("cores")).unwrap();
            std::fs::write(src.join("DARKOS-PORT"), "1\n").unwrap();
            let assets: Vec<_> = parts.iter().enumerate().map(|(i, (path, data, packed))| serde_json::json!({"path":path, "size":data.len(),
                "sha256":store::sha256_hex(data), "package":{"version":"2", "url":format!("{base}/part/{i}"), "size":packed.len(), "sha256":store::sha256_hex(packed)}})).collect();
            std::fs::write(src.join("asset-packages.json"), serde_json::json!({"format":1, "assets":assets}).to_string()).unwrap();
            archive = pack(&tar, &src, ".");
            let (seen, card, missing) = (at_404.clone(), root.clone(), marks.join("404"));
            let missed = move || {
                std::fs::write(&missing, b"").unwrap();
                *seen.lock().unwrap() = Some(image(&card));
            };
            vec![("/app", Reply::File(archive.clone())), ("/part/0", Reply::File(parts[0].2.clone())), ("/part/1", Reply::File(parts[1].2.clone())),
                ("/part/2", Reply::Late(ready.clone(), Box::new(missed), parts[2].2.clone()))]
        });
        let rel = Release { version: "2".into(), ..server.release("/app", &archive) };
        let sizes: Vec<usize> = parts.iter().map(|(_, _, packed)| packed.len()).collect();

        let mut journal = Journal::new();
        for d in [&root, &downloads, &marks] {
            journal.watch(d, None);
        }
        let mut broken = Vec::new();
        let mut promise = |ok: bool, what: &str, seen: String| if !ok { broken.push(format!("{folder:?} {what}: {seen}")) };
        let deaf = journal.deaf(&[&root, &app]);
        promise(deaf.is_empty(), "Z0 the journal hears the card before", format!("{deaf:?}"));
        let before = image(&root);
        let unpacked = std::cell::Cell::new(0);
        let counting = |_: &Path, _: &Path, _: u64, _: &dyn Fn(&str) -> bool, _: &dyn Fn(u64)| {
            unpacked.set(unpacked.get() + 1);
            Ok(Vec::new())
        };
        mark("start");
        let result = super::brick::install_folder_with(&HTTP_TOOLS, &rel, "", &p, &Cancel::new(), &|_| {}, &plenty, &counting, folder);
        mark("end");
        let events = journal.events();
        let after = image(&root);
        let deaf = journal.deaf(&[&root, &app]);
        promise(deaf.is_empty(), "Z0 the journal hears the card after", format!("{deaf:?}"));

        let at = |name: &str| events.iter().position(|(path, _)| *path == marks.join(name));
        let (start, missing, end) = (at("start").expect("start"), at("404"), at("end").expect("end"));
        promise(missing.is_some_and(|m| start < m && m < end), "Z0 the third part was asked for", format!("{:?}", server.base));
        promise(result.as_ref().is_err_and(|e| e.contains("isn't on the server")), "Z1 the reason", format!("{result:?}"));
        promise(unpacked.get() == 0, "Z2 nothing is unpacked", format!("{} times", unpacked.get()));
        let between = |inside: &Path| events[start..end].iter().filter(|(path, _)| path.starts_with(inside)).collect::<Vec<_>>();
        let touched: Vec<String> = events[start..end].iter().enumerate().filter(|(_, (path, _))| path.starts_with(&root))
            .map(|(i, (path, mask))| format!("{} {mask:#x} {} the 404", path.display(), if missing.is_some_and(|m| start + i < m) { "before" } else { "after" })).collect();
        promise(touched.is_empty(), "Z3 the card is never touched", format!("{touched:#?}"));
        let seen = at_404.lock().unwrap().take();
        promise(seen.as_ref() == Some(&before) && after == before, "Z4 the card is the same", format!("{before:#?} {seen:#?} {after:#?}"));
        let resumable = downloads.join("download-2.tar.gz");
        let foreign: Vec<_> = between(&downloads).into_iter().filter(|(path, _)| *path != resumable
            && !(0..3).any(|i| *path == downloads.join(format!("asset-{i}.tar.gz")))).collect();
        let left: Vec<_> = std::fs::read_dir(&downloads).into_iter().flatten().flatten().map(|e| e.path()).collect();
        promise(foreign.is_empty() && left == [resumable.clone()] && std::fs::read(&resumable).is_ok_and(|b| b == archive),
            "Z5 only the finished app stays to be resumed", format!("{foreign:?} {left:?}"));
        let first = server.take_hits();
        promise(first == [hit("/app", None, 200, archive.len()), hit("/part/0", None, 200, sizes[0]), hit("/part/1", None, 200, sizes[1]), hit("/part/2", None, 404, 0)],
            "Z0 the requests of the first try", format!("{first:?}"));

        ready.store(true, Ordering::SeqCst);
        let result = super::brick::install_folder_with(&HTTP_TOOLS, &rel, "", &p, &Cancel::new(), &|_| {}, &plenty, &crate::untar::unpack_file_skipping, folder);
        let second = server.take_hits();
        promise(result.is_ok() && release_of(&p, "app") == "2" && second == [hit("/app", Some(archive.len()), 416, 0), hit("/part/0", None, 200, sizes[0]),
            hit("/part/1", None, 200, sizes[1]), hit("/part/2", None, 200, sizes[2])], "Z6 the next try fetches the parts and no byte of the app", format!("{result:?} {second:?}"));
        broken
    }

    #[test]
    fn a_missing_last_part_never_touches_the_card_and_the_next_try_resumes() {
        if !super::tests::real_curl() {
            return;
        }
        let broken: Vec<String> = [super::brick::Folder::Brick, super::brick::Folder::Darkos].into_iter().flat_map(a_late_part_is_missing).collect();
        assert!(broken.is_empty(), "{}", broken.join("\n"));
    }

    #[test]
    fn small_update_moves_the_core_keeps_players_files_and_restores_the_complete_old_app() {
        let dir = TestDir::new("small-brick-update");
        let p = card(&dir);
        let before = players_files(&p);
        let (mut rel, tar) = app_tarball(&dir, "9", Some("9"), START);
        let src = dir.join("app-src-9");
        let data = std::fs::read(src.join("cores/gpsp_libretro.so")).unwrap();
        std::fs::create_dir_all(p.join("app/cores")).unwrap();
        std::fs::write(p.join("app/cores/gpsp_libretro.so"), &data).unwrap();
        std::fs::remove_dir_all(src.join("cores")).unwrap();
        let inventory = serde_json::json!({"format":1,"assets":[{"path":"cores/gpsp_libretro.so", "size":data.len(),
            "sha256":store::sha256_hex(&data), "package":{"version":"9", "url":"https://blocked.invalid/not-needed",
            "size":1,"sha256":"00"}}]});
        std::fs::write(src.join("asset-packages.json"), serde_json::to_vec(&inventory).unwrap()).unwrap();
        assert!(Command::new("tar").arg("-czf").arg(&tar).arg("-C").arg(&src).arg(".").status().unwrap().success());
        rel.size = std::fs::metadata(&tar).unwrap().len();
        rel.sha256 = store::sha256_file(&tar).unwrap();
        install(&rel, &dir, &p).unwrap();
        assert_eq!(release_of(&p, "app"), "9");
        assert_eq!(players_files(&p), before);
        assert_eq!(std::fs::read(p.join("app/cores/gpsp_libretro.so")).unwrap(), data);
        assert!(!p.join("app.previous/cores/gpsp_libretro.so").exists(), "no bulk copy of unchanged assets");
        assert_eq!(std::fs::read(p.join("start.sh")).unwrap(), include_bytes!("../deploy/brick/boot.sh"));
        // The test build exits before confirming its first frame. The real fixed boot script must put back
        // both the old executable tree and the moved core, preserving the player's data.
        assert!(Command::new("sh").arg(p.join("start.sh")).env("BRICK_DATA", &p).status().unwrap().success());
        assert_eq!(release_of(&p, "app"), "1");
        assert_eq!(std::fs::read(p.join("app/cores/gpsp_libretro.so")).unwrap(), data);
        assert!(!p.join("app/.asset-moves").exists() && !p.join("storage/pocket-ui/update-pending").exists());
        // A write failure after the assets have moved must restore them before removing app.new.
        let fail_ready = |a: &Path, into: &Path, l: u64, skip: &dyn Fn(&str) -> bool, read: &dyn Fn(u64)| {
            let entries = crate::untar::unpack_file_skipping(a, into, l, skip, read)?;
            std::fs::create_dir(into.join(".ready"))?;
            Ok(entries)
        };
        let url = format!("file://{}/update.json", dir.display());
        assert!(install_brick_with(&TOOLS, &rel, &url, &p, &Cancel::new(), &|_| {}, &plenty, &fail_ready).is_err());
        assert_eq!(release_of(&p, "app"), "1");
        assert_eq!(std::fs::read(p.join("app/cores/gpsp_libretro.so")).unwrap(), data);
        assert!(!p.join("app.new").exists() && !p.join("app/.asset-moves").exists());
    }

    mod delta_tests;
    mod darkos_tests;
    mod baseos_tests;
}

#[cfg(test)]
mod crash_tests;
#[cfg(test)]
mod download_tests;

#[cfg(test)]
mod usage_ping_tests {
    use super::*;
    use crate::testutil::TestDir;

    #[test]
    fn usage_ping_rejects_non_https_in_production() {
        assert!(!send_usage_ping("http://127.0.0.1:9/update-check-h700.json"));
        assert!(!send_usage_ping("file:///etc/hosts"));
    }

    #[test]
    fn usage_ping_fetches_silently_and_swallows_errors() {
        let dir = TestDir::new("usage-ping-curl");
        let log = dir.join("called.txt");
        let ok_curl = dir.join("curl-ok");
        std::fs::write(&ok_curl, format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\nexit 0\n", log.display())).unwrap();
        let fail_curl = dir.join("curl-fail");
        std::fs::write(&fail_curl, "#!/bin/sh\nexit 22\n").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&ok_curl, std::fs::Permissions::from_mode(0o755)).unwrap();
            std::fs::set_permissions(&fail_curl, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        let target = "https://github.com/robbyczgw-cla/pocket-ui/releases/download/usage-1/update-check-0.8.1-h700.json";
        let tools_ok = Tools { curl: ok_curl.to_str().unwrap(), ..TOOLS };
        assert!(send_usage_ping_with(&tools_ok, target, "=https", "=https"));
        let args = std::fs::read_to_string(&log).unwrap();
        assert_eq!(args.lines().next(), Some("-q"), "first curl arg must disable .curlrc: {args}");
        assert!(args.contains(target) && args.contains("--max-filesize") && args.contains("=https"), "{args}");
        let tools_fail = Tools { curl: fail_curl.to_str().unwrap(), ..TOOLS };
        assert!(!send_usage_ping_with(&tools_fail, target, "=https", "=https"));
    }
}
