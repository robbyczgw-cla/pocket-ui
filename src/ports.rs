//! PortMaster ports, installed through PortMaster's own `harbourmaster` CLI (it checks md5s, fetches
//! runtimes and writes the launch script). Ready-to-run ports and ports that need the player's own game
//! files (`needs_files`; what to copy where is `port_files`).
//! Catalog: PortMaster-New `ports.json`, cached in the data directory for a day.

use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, SystemTime};

use serde::Deserialize;

pub const PORTS_DIR: &str = "/storage/roms/ports";
const CATALOG_URL: &str = "https://github.com/PortsMaster/PortMaster-New/releases/latest/download/ports.json";
const PM_DIR: &str = "/storage/roms/ports/PortMaster";

#[derive(Clone, Debug, Default)]
pub struct Port {
    /// Catalog id, e.g. "2048.zip".
    pub name: String,
    pub title: String,
    pub desc: String,
    pub genres: Vec<String>,
    pub size: u64,
    /// First installed item, e.g. "2048.sh"; its presence means installed.
    pub launcher: String,
    /// The port's folder in roms/ports, e.g. "sprout" (its first item that is not a script).
    pub dir: String,
    /// Not ready to run: the player has to copy files from their own copy of the game.
    pub needs_files: bool,
    /// PortMaster's instructions for those files (`attr.inst`), as they are.
    pub instructions: String,
    /// The catalogue's checksum of this version (`source.md5`); an installed port with another one is out of date.
    pub md5: String,
    /// Can't run on this handheld and is listed only because it is already installed (`parse_catalog_with`):
    /// Remove, never Install or Update.
    pub remove_only: bool,
}

#[derive(Deserialize)]
struct Catalog {
    ports: std::collections::HashMap<String, Entry>,
}

#[derive(Deserialize)]
struct Entry {
    name: String,
    items: Vec<String>,
    attr: Attr,
    source: Source,
}

#[derive(Deserialize)]
struct Attr {
    title: String,
    #[serde(default)]
    desc: String,
    #[serde(default)]
    genres: Vec<String>,
    #[serde(default)]
    rtr: bool,
    #[serde(default)]
    arch: Vec<String>,
    #[serde(default)]
    reqs: serde_json::Value,
    #[serde(default)]
    min_glibc: Option<String>,
    #[serde(default)]
    exp: bool,
    #[serde(default)]
    inst: Option<String>,
    /// Engine packages the port mounts at its start ("mono-6.12.0.122-aarch64.squashfs", "weston_pkg_0.2"): a list, or
    /// rarely a single name.
    #[serde(default)]
    runtime: serde_json::Value,
}

#[derive(Deserialize)]
struct Source {
    #[serde(default)]
    size: u64,
    #[serde(default)]
    md5: String,
}

/// Non-experimental ports supported by this handheld, ready to run or not, sorted by title. On the standalone TrimUI
/// and BaseOS cards, ports requiring missing controls, desktop graphics, Westonpack, RetroArch, or a newer C library
/// are left out.
pub fn parse_catalog(json: &[u8]) -> Vec<Port> {
    let (capabilities, max_glibc) = match card_capabilities() {
        Some((caps, glibc)) => (Some(caps), glibc),
        None => (None, (2, 33)),
    };
    parse_catalog_with(json, capabilities.as_deref(), max_glibc, &|launcher| Path::new(PORTS_DIR).join(launcher).exists())
}

#[cfg(test)]
fn parse_catalog_for(json: &[u8], capabilities: Option<&[&str]>) -> Vec<Port> {
    parse_catalog_with(json, capabilities, (2, 33), &|_| false)
}

#[cfg(test)]
fn parse_catalog_for_glibc(json: &[u8], capabilities: Option<&[&str]>, max_glibc: (u32, u32)) -> Vec<Port> {
    parse_catalog_with(json, capabilities, max_glibc, &|_| false)
}

/// `installed(launcher)`: a port that can't run here but is already on the card stays listed, so its Remove still
/// takes the whole port away (the shelf's Delete would leave its folder behind).
fn parse_catalog_with(json: &[u8], capabilities: Option<&[&str]>, max_glibc: (u32, u32), installed: &dyn Fn(&str) -> bool) -> Vec<Port> {
    let Ok(catalog) = serde_json::from_slice::<Catalog>(json) else { return Vec::new() };
    let allow_armhf = capabilities.is_some_and(|caps| caps.contains(&"armhf"));
    let mut ports: Vec<Port> = catalog
        .ports
        .into_values()
        .filter(|e| !e.attr.exp && e.attr.arch.iter().any(|a| a == "aarch64" || (allow_armhf && a == "armhf")))
        .filter(|e| capabilities.is_none_or(|caps| requirements_match(&e.attr.reqs, caps) && stock_glibc_supports_max(e.attr.min_glibc.as_deref(), max_glibc)
            && (!unsupported_on_trimui(&e.name, &e.attr.runtime) || e.items.iter().find(|i| i.ends_with(".sh")).is_some_and(|l| installed(l)))))
        .filter_map(|e| {
            let remove_only = capabilities.is_some() && unsupported_on_trimui(&e.name, &e.attr.runtime);
            let launcher = e.items.iter().find(|i| i.ends_with(".sh"))?.clone();
            let dir = port_dir(&e.items)?;
            Some(Port {
                name: e.name,
                title: e.attr.title,
                desc: e.attr.desc.split_whitespace().collect::<Vec<_>>().join(" "),
                genres: e.attr.genres,
                size: e.source.size,
                launcher,
                dir,
                needs_files: !e.attr.rtr,
                instructions: e.attr.inst.unwrap_or_default().replace("\r\n", "\n").trim().to_string(),
                md5: e.source.md5,
                remove_only,
            })
        })
        .collect();
    ports.sort_by(|a, b| a.title.to_lowercase().cmp(&b.title.to_lowercase()));
    ports
}

/// The standalone TrimUI card owns this runtime. Cards started inside another system leave PortMaster to it.
pub fn trimui_standalone() -> bool {
    #[cfg(feature = "brick")]
    { crate::device::brick() && crate::brick_profile::standalone() }
    #[cfg(not(feature = "brick"))]
    { false }
}

/// BaseOS on Anbernic H700 runs the same card-owned PortMaster helper and runtime architecture.
pub fn baseos_standalone() -> bool {
    crate::device::baseos_host()
}

/// Any card-owned standalone PortMaster runtime (TrimUI Brick/Smart Pro or BaseOS H700).
pub fn card_standalone() -> bool {
    trimui_standalone() || baseos_standalone()
}

/// Whether the existing PortMaster browser can install games on this system.
pub fn offered() -> bool {
    // PortMaster is a Linux program: Android's handheld view has none (`device::ANDROID_HIDES`'s kind of row).
    if crate::device::android_profile() { return false; }
    if baseos_standalone() { return true; }
    if !can_start() { return false; }
    #[cfg(feature = "brick")]
    if crate::device::brick() { return crate::brick_profile::standalone(); }
    true
}

/// Whether a port can start on this system at all. PaperPlaneOS has neither PortMaster's runtime nor ROCKNIX's start scripts,
/// and its list of systems leaves the folder out; a port can still come from Recent games or a list of its own.
pub fn can_start() -> bool {
    #[cfg(feature = "brick")]
    { !crate::paperplane::host() }
    #[cfg(not(feature = "brick"))]
    { true }
}

/// Said where [`can_start`] is false.
pub const CANT_START: &str = "Ports can't start on this system. The game itself is fine.";

/// PortMaster capabilities for BaseOS 1.6.0 on Anbernic H700 (64-bit aarch64 + 32-bit armhf userspace,
/// Mali-G31 GLES + Vulkan 1.1, GLIBC 2.35, 1 GB RAM; desktop OpenGL is not claimed).
pub fn baseos_capabilities_for(model: Option<crate::device::Model>) -> Vec<&'static str> {
    let mut caps = vec!["aarch64", "armhf", "vulkan", "1gb", "analog_0"];
    let (screen, sticks) = match model {
        Some(crate::device::Model::H700(b)) => {
            let count = if b.key == "rg40xx-v" { 1 } else if b.sticks { 2 } else { 0 };
            (b.screen, count)
        }
        _ => ((640, 480), 0),
    };
    if sticks >= 1 { caps.push("analog_1"); }
    if sticks >= 2 { caps.push("analog_2"); }
    match screen {
        (720, 720) => caps.extend(["720x720", "1:1", "hires"]),
        (720, 480) => caps.extend(["720x480", "3:2", "lowres"]),
        _ => caps.extend(["640x480", "4:3", "lowres"]),
    }
    caps
}

fn card_capabilities() -> Option<(Vec<&'static str>, (u32, u32))> {
    if baseos_standalone() {
        return Some((baseos_capabilities_for(crate::device::current().model), (2, 35)));
    }
    trimui_capabilities().map(|caps| (caps, (2, 33)))
}

fn trimui_capabilities() -> Option<Vec<&'static str>> {
    if !trimui_standalone() { return None; }
    #[cfg(feature = "brick")]
    {
        use crate::brick_profile::Board;
        let board = crate::brick_profile::board().unwrap_or(Board::Brick);
        // Stock firmware is aarch64 with GLES. Desktop GL, Vulkan, armhf and heavy-port performance
        // are deliberately not claimed. Brick Pro keeps its separate, experimental device profile.
        let mut caps = vec!["aarch64", "analog_0", "hires", "1gb"];
        if board.sticks() { caps.extend(["analog_1", "analog_2"]); }
        if matches!(board, Board::SmartPro | Board::SmartProS) { caps.extend(["1280x720", "16:9", "wide"]); } else { caps.extend(["1024x768", "4:3"]); }
        Some(caps)
    }
    #[cfg(not(feature = "brick"))]
    { None }
}

/// PortMaster's requirement syntax: every entry must match; alternatives use `|`, absence uses `!`.
/// Older catalogues used a dictionary of requirement names; null means no requirements.
fn requirements_match(requirements: &serde_json::Value, capabilities: &[&str]) -> bool {
    let matches = |requirement: &str| {
        if requirement.is_empty() { return true; }
        let (wanted, requirement) = requirement.strip_prefix('!').map_or((true, requirement), |r| (false, r));
        requirement.split('|').any(|r| capabilities.contains(&r)) == wanted
    };
    match requirements {
        serde_json::Value::Null => true,
        serde_json::Value::Array(reqs) => reqs.iter().all(|r| r.as_str().is_some_and(matches)),
        serde_json::Value::Object(reqs) => reqs.keys().all(|r| matches(r)),
        _ => false,
    }
}

/// Westonpack ports run their game inside a Weston compositor on DRM. Stock TrimUI has no seat for it (no logind or
/// seatd, no VT in the port's root) and pocket-fb owns the screen, so Weston stops at once and the port hangs behind a
/// dimmed shelf until Quit (measured 29.11.2026, Alex the Allegator 4). Not offered there.
fn needs_compositor(runtime: &serde_json::Value) -> bool {
    let weston = |name: &str| name.trim().to_ascii_lowercase().starts_with("weston");
    match runtime {
        serde_json::Value::String(name) => weston(name),
        serde_json::Value::Array(names) => names.iter().any(|n| n.as_str().is_some_and(weston)),
        _ => false,
    }
}

/// Ports that are a libretro core started through RetroArch (`$raloc/retroarch -L <core>`). The standalone TrimUI card
/// has no RetroArch, so they end at once with "retroarch: No such file or directory" (measured 29.11.2026: 2048,
/// Quake). The catalogue says nothing about it; this is every one among the ports offered there, from their launchers.
const NEEDS_RETROARCH: [&str; 6] = ["2048.zip", "quake.zip", "cave.story.zip", "rick.dangerous.zip", "mr.boom.zip", "dinothawr.zip"];

/// Can't run on the standalone TrimUI card: a Westonpack port or a RetroArch core.
fn unsupported_on_trimui(name: &str, runtime: &serde_json::Value) -> bool {
    needs_compositor(runtime) || NEEDS_RETROARCH.contains(&name)
}

fn stock_glibc_supports_max(minimum: Option<&str>, max: (u32, u32)) -> bool {
    let Some(minimum) = minimum.filter(|v| !v.is_empty()) else { return true; };
    let parts: Option<Vec<u32>> = minimum.split('.').map(|v| v.parse().ok()).collect();
    parts.is_some_and(|p| p.len() >= 2 && (p[0], p[1]) <= max)
}

fn helper_path() -> PathBuf {
    std::env::var_os("BRICK_PORTMASTER_HELPER").map(PathBuf::from).unwrap_or_else(|| {
        PathBuf::from(std::env::var_os("BRICK_APP").unwrap_or_else(|| "/storage/pocket-ui".into())).join("bin/portmaster")
    })
}

fn helper_command(helper: &Path, action: &str) -> Command {
    // A FAT card has no reliable execute bits. Pass arguments separately, including the launcher's filename.
    let mut command = Command::new("sh");
    command.arg(helper).arg(action);
    command
}

/// A port stays a standalone guest, with the same private session for pause and quit as on ROCKNIX.
/// `run` checks the runtime in the child; it never downloads without the store's explicit offer.
pub fn card_launch_command(launcher: &Path) -> Option<Command> {
    card_standalone().then(|| launch_command(&helper_path(), launcher))
}

pub fn trimui_launch_command(launcher: &Path) -> Option<Command> {
    trimui_standalone().then(|| launch_command(&helper_path(), launcher))
}

fn launch_command(helper: &Path, launcher: &Path) -> Command {
    let mut command = helper_command(helper, "run");
    command.arg(launcher).current_dir("/tmp");
    command
}

pub fn pm_dir() -> PathBuf {
    if card_standalone() {
        if let Some(home) = std::env::var_os("BRICK_PORTMASTER_HOME") { return home.into(); }
    }
    PathBuf::from(PM_DIR)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RuntimeStatus { Missing, Outdated, Ready }

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct DownloadProgress {
    pub stage: String,
    pub done: u64,
    pub total: u64,
}

pub type DownloadReporter = dyn Fn(DownloadProgress) + Send + Sync;
pub use crate::update::Cancel as DownloadCancel;

/// A cheap, offline check of the pinned runtime; never installs or downloads.
pub fn runtime_status() -> Result<RuntimeStatus, String> {
    let output = helper_command(&helper_path(), "status").output().map_err(|e| e.to_string())?;
    if output.status.success() { return Ok(RuntimeStatus::Ready); }
    if output.status.code() == Some(1) {
        return Ok(if String::from_utf8_lossy(&output.stdout).trim() == "outdated" { RuntimeStatus::Outdated } else { RuntimeStatus::Missing });
    }
    command_result("runtime status", output).map(|()| RuntimeStatus::Missing)
}

/// Called only after the player accepts the store's one-time download offer.
pub fn install_runtime(report: &DownloadReporter, cancel: &DownloadCancel) -> Result<(), String> {
    command_result("runtime ensure", output_with_progress(&mut helper_command(&helper_path(), "ensure"), report, cancel).map_err(|e| e.to_string())?)
}

/// Explicit removal from a worker: preserve engine runtimes/config, port folders and HOME saves.
pub fn remove_runtime(report: &DownloadReporter, cancel: &DownloadCancel) -> Result<(), String> {
    command_result("runtime remove-runtime", output_with_progress(&mut helper_command(&helper_path(), "remove-runtime"), report, cancel).map_err(|e| e.to_string())?)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RuntimeSpace { pub needed_kib: u64, pub available_kib: u64 }

/// Workers only: numerical card capacity for translated optional-runtime offers.
pub fn runtime_space() -> Result<RuntimeSpace, String> {
    let output = helper_command(&helper_path(), "space").output().map_err(|e| e.to_string())?;
    let space = parse_runtime_space(&String::from_utf8_lossy(&output.stdout));
    command_result("runtime space", output)?;
    space.ok_or_else(|| "Could not check free card space.".into())
}

fn parse_runtime_space(text: &str) -> Option<RuntimeSpace> {
    let mut fields = text.split_whitespace();
    let needed_kib = fields.next()?.strip_prefix("needed_kib=")?.parse().ok()?;
    let available_kib = fields.next()?.strip_prefix("available_kib=")?.parse().ok()?;
    (needed_kib > 0 && fields.next().is_none()).then_some(RuntimeSpace { needed_kib, available_kib })
}

fn parse_progress(text: &str) -> Option<DownloadProgress> {
    let mut fields = text.trim().split('|');
    let progress = DownloadProgress { stage: fields.next()?.to_string(), done: fields.next()?.parse().ok()?, total: fields.next()?.parse().ok()? };
    (fields.next().is_none() && (progress.total == 0 || progress.done <= progress.total)).then_some(progress)
}

fn output_with_progress(command: &mut Command, report: &DownloadReporter, cancel: &DownloadCancel) -> std::io::Result<std::process::Output> {
    output_with_progress_using(command, report, cancel, &crate::covers::game_on)
}

/// Only workers wait for this lock. B's token exists before spawning, so queued jobs can stop too.
fn output_with_progress_using(command: &mut Command, report: &DownloadReporter, cancel: &DownloadCancel, game_on: &(dyn Fn() -> bool + Sync)) -> std::io::Result<std::process::Output> {
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::process::Stdio;
    static NEXT: AtomicU64 = AtomicU64::new(0);
    let stopped = || cancel.is_cancelled() || game_on();
    let cancelled = || std::io::Error::new(std::io::ErrorKind::Interrupted, "Download cancelled.");
    if stopped() { return Err(cancelled()); }
    let _job = crate::optional_data::lock(cancel).ok_or_else(cancelled)?;
    let path = std::env::temp_dir().join(format!("pocket-portmaster-{}-{}.progress", std::process::id(), NEXT.fetch_add(1, Ordering::Relaxed)));
    let stdout = path.with_extension("stdout");
    let stderr = path.with_extension("stderr");
    struct Cleanup(Vec<PathBuf>);
    impl Drop for Cleanup { fn drop(&mut self) { for path in &self.0 { let _ = std::fs::remove_file(path); } } }
    let _cleanup = Cleanup(vec![path.clone(), stdout.clone(), stderr.clone()]);
    let out = std::fs::File::create(&stdout)?;
    let err = std::fs::File::create(&stderr)?;
    if stopped() { return Err(cancelled()); }
    // File-backed output cannot fill a pipe while the worker polls progress/cancellation.
    #[cfg(target_os = "linux")]
    crate::control::die_with_parent(command);
    let mut child = command.env("BRICK_PORTMASTER_PROGRESS", &path).stdout(Stdio::from(out)).stderr(Stdio::from(err)).spawn()?;
    let mut previous = None;
    let mut terminating = false;
    let status = loop {
        if let Some(progress) = std::fs::read_to_string(&path).ok().and_then(|s| parse_progress(&s)) {
            if previous.as_ref() != Some(&progress) { report(progress.clone()); previous = Some(progress); }
        }
        if stopped() && !terminating {
            // The helper forwards TERM and waits until its resumable download checkpoint is on card.
            unsafe { libc::kill(child.id() as i32, libc::SIGTERM); }
            terminating = true;
        }
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) => std::thread::sleep(Duration::from_millis(100)),
            Err(error) => {
                unsafe { libc::kill(child.id() as i32, libc::SIGTERM); }
                let _ = child.wait();
                return Err(error);
            }
        }
    };
    if terminating || stopped() { return Err(cancelled()); }
    Ok(std::process::Output { status, stdout: std::fs::read(stdout)?, stderr: std::fs::read(stderr)? })
}

/// Loads the catalog, downloading it again when the cached copy is older than a day.
pub fn catalog(data_dir: &Path) -> Result<Vec<Port>, String> {
    catalog_with_cancel(data_dir, &DownloadCancel::new())
}

pub fn catalog_with_cancel(data_dir: &Path, cancel: &DownloadCancel) -> Result<Vec<Port>, String> {
    if cancel.is_cancelled() { return Err("Download cancelled.".into()); }
    let cache = data_dir.join("ports.json");
    let fresh = std::fs::metadata(&cache)
        .and_then(|m| m.modified())
        .is_ok_and(|t| SystemTime::now().duration_since(t).unwrap_or_default() < Duration::from_secs(86_400));
    if !fresh {
        let _ = std::fs::create_dir_all(data_dir);
        let tmp = cache.with_extension("part");
        let mut download = Command::new("curl");
        if card_standalone() { download.args(["--limit-rate", "512k"]); }
        download.args(["-fsSL", "--connect-timeout", "20", "--max-time", "120", "-o"])
            .arg(&tmp).arg(CATALOG_URL);
        let result = output_with_progress(&mut download, &|_| {}, cancel);
        let ok = result.as_ref().is_ok_and(|out| out.status.success());
        if ok {
            let _ = std::fs::rename(&tmp, &cache);
        } else {
            let _ = std::fs::remove_file(&tmp);
            if cancel.is_cancelled() || crate::covers::game_on() { return Err("Download cancelled.".into()); }
            // The player reads "Check Wi-Fi" or keeps yesterday's list; the log keeps curl's reason.
            match &result {
                Ok(out) => failure_log("catalogue download (curl)", &out.status, &String::from_utf8_lossy(&out.stderr), &String::from_utf8_lossy(&out.stdout))
                    .iter().for_each(|line| println!("{line}")),
                Err(error) => println!("ports: catalogue download (curl) failed: {error}"),
            }
        }
    }
    let bytes = std::fs::read(&cache).map_err(|_| crate::net_check::refine("Couldn't load the PortMaster catalogue. Check Wi-Fi."))?;
    Ok(parse_catalog(&bytes))
}

/// The port's folder among its items: the first that is not a script ("sprout" of ["SPROUT.sh", "sprout"]).
fn port_dir(items: &[String]) -> Option<String> {
    items.iter().find(|i| !i.ends_with(".sh")).map(|i| i.trim_end_matches('/').to_string()).filter(|d| !d.is_empty() && !d.contains('/'))
}

/// What an installed port's own port.json says (PortMaster writes it into the port's folder).
#[derive(Clone, Debug, PartialEq)]
pub struct InstalledPort {
    pub title: String,
    pub dir: String,
    pub rtr: bool,
    pub instructions: String,
    /// When port.json was written: PortMaster writes it last when it installs.
    pub written: Option<SystemTime>,
}

#[derive(Deserialize)]
struct PortJson {
    #[serde(default)]
    items: Vec<String>,
    attr: PortJsonAttr,
}

#[derive(Deserialize)]
struct PortJsonAttr {
    #[serde(default)]
    title: String,
    // A port.json without it is an old, hand-made one: treat it as ready to run, never block it.
    #[serde(default = "yes")]
    rtr: bool,
    #[serde(default)]
    inst: Option<String>,
}

fn yes() -> bool {
    true
}

/// The installed port that `launcher` (/storage/roms/ports/SPROUT.sh) starts: the port.json in a folder of
/// `ports_dir` whose items name that script.
pub fn installed_port(ports_dir: &Path, launcher: &Path) -> Option<InstalledPort> {
    let script = launcher.file_name()?.to_str()?;
    for entry in std::fs::read_dir(ports_dir).ok()?.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.eq_ignore_ascii_case("PortMaster") || !entry.path().is_dir() {
            continue;
        }
        let json = entry.path().join("port.json");
        let Ok(bytes) = std::fs::read(&json) else { continue };
        let Ok(info) = serde_json::from_slice::<PortJson>(&bytes) else { continue };
        if !info.items.iter().any(|i| i == script) {
            continue;
        }
        return Some(InstalledPort {
            title: if info.attr.title.is_empty() { script.trim_end_matches(".sh").to_string() } else { info.attr.title },
            dir: name,
            rtr: info.attr.rtr,
            instructions: info.attr.inst.unwrap_or_default().trim().to_string(),
            written: std::fs::metadata(&json).and_then(|m| m.modified()).ok(),
        });
    }
    None
}

/// Every installed port that says it is not ready to run (`rtr: false`): the ports that need the player's files, for
/// the web companion's upload page (`web::files`). Sorted by title.
pub fn installed_needing_files(ports_dir: &Path) -> Vec<InstalledPort> {
    let mut out = Vec::new();
    for entry in std::fs::read_dir(ports_dir).into_iter().flatten().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.eq_ignore_ascii_case("PortMaster") || !entry.path().is_dir() {
            continue;
        }
        let json = entry.path().join("port.json");
        let Ok(bytes) = std::fs::read(&json) else { continue };
        let Ok(info) = serde_json::from_slice::<PortJson>(&bytes) else { continue };
        if info.attr.rtr {
            continue;
        }
        out.push(InstalledPort {
            title: if info.attr.title.is_empty() { name.clone() } else { info.attr.title },
            dir: name,
            rtr: false,
            instructions: info.attr.inst.unwrap_or_default().trim().to_string(),
            written: std::fs::metadata(&json).and_then(|m| m.modified()).ok(),
        });
    }
    out.sort_by_key(|p| p.title.to_lowercase());
    out
}

pub fn installed(port: &Port) -> bool {
    Path::new(PORTS_DIR).join(&port.launcher).exists()
}

/// Screenshot cached by PortMaster (`config/images_pm`), or the one inside an installed port.
pub fn preview(port: &Port) -> Option<PathBuf> {
    let stem = port.name.trim_end_matches(".zip");
    cached_screenshots(stem).into_iter().chain(launcher_images(&port.launcher)).find(|p| p.exists())
}

/// PortMaster's own copies of a port's screenshot, `config/images_pm/<name>.screenshot.jpg|png`.
fn cached_screenshots(stem: &str) -> Vec<PathBuf> {
    let cached = pm_dir().join("config/images_pm");
    ["jpg", "png"].iter().map(|ext| cached.join(format!("{stem}.screenshot.{ext}"))).collect()
}

/// What an installed port's own `port.json` tells (one read of every port folder, see [`installed_index`]).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Installed {
    /// The catalogue name ("cceleste.zip").
    pub name: String,
    /// The version installed (`status.md5`); None for a port.json PortMaster did not write.
    pub md5: Option<String>,
    /// Pictures of the port, best first: its cover, its screenshot, PortMaster's cached copy of it.
    pub images: Vec<PathBuf>,
}

#[derive(Deserialize)]
struct IndexJson {
    #[serde(default)]
    name: String,
    #[serde(default)]
    items: Vec<String>,
    #[serde(default)]
    attr: IndexAttr,
    #[serde(default)]
    status: Option<IndexStatus>,
}

#[derive(Deserialize, Default)]
struct IndexAttr {
    #[serde(default)]
    image: Option<IndexImage>,
}

#[derive(Deserialize, Default)]
struct IndexImage {
    #[serde(default)]
    screenshot: Option<String>,
    #[serde(default)]
    covers: Vec<String>,
}

#[derive(Deserialize)]
struct IndexStatus {
    #[serde(default)]
    md5: Option<String>,
}

/// Every installed port by its launch script ("Animal Kart.sh"), from the port.json files in `ports_dir`'s folders. A
/// launcher's folder is not always named like it (`Animal Kart.sh` starts `animalkart/`), so the shelf's art is found
/// through the port.json, never by the script's name.
pub fn scan_installed(ports_dir: &Path) -> std::collections::HashMap<String, Installed> {
    let mut out = std::collections::HashMap::new();
    for entry in std::fs::read_dir(ports_dir).into_iter().flatten().flatten() {
        let dir = entry.path();
        if entry.file_name().to_string_lossy().eq_ignore_ascii_case("PortMaster") || !dir.is_dir() {
            continue;
        }
        let Ok(bytes) = std::fs::read(dir.join("port.json")) else { continue };
        let Ok(info) = serde_json::from_slice::<IndexJson>(&bytes) else { continue };
        let image = info.attr.image.unwrap_or_default();
        let mut images: Vec<PathBuf> = image.covers.iter().map(|f| dir.join(f)).collect();
        images.extend(image.screenshot.iter().map(|f| dir.join(f)));
        images.extend(["screenshot.jpg", "screenshot.png"].iter().map(|f| dir.join(f)));
        images.extend(cached_screenshots(info.name.trim_end_matches(".zip")));
        let md5 = info.status.and_then(|s| s.md5).filter(|m| !m.is_empty());
        for script in info.items.iter().filter(|i| i.ends_with(".sh")) {
            out.insert(script.clone(), Installed { name: info.name.clone(), md5: md5.clone(), images: images.clone() });
        }
    }
    out
}

type Index = std::sync::Arc<std::collections::HashMap<String, Installed>>;

#[derive(Clone, Default)]
struct IndexSnapshot {
    index: Index,
    revision: u64,
}

#[derive(Default)]
struct IndexState {
    published: std::sync::Mutex<IndexSnapshot>,
    invalidated: std::sync::atomic::AtomicU64,
}

struct IndexCache {
    state: std::sync::Arc<IndexState>,
    wake: std::sync::mpsc::SyncSender<()>,
}

impl IndexCache {
    /// Both the directory stat and the full scan belong to this worker. It holds the publication lock only to
    /// exchange finished snapshots; dropping the old map also happens outside that lock.
    fn start(
        mut stamp: impl FnMut() -> Option<SystemTime> + Send + 'static,
        mut scan: impl FnMut() -> std::collections::HashMap<String, Installed> + Send + 'static,
        mut notify: impl FnMut() + Send + 'static,
    ) -> Self {
        use std::sync::atomic::Ordering;
        let state = std::sync::Arc::new(IndexState::default());
        let worker = state.clone();
        let (wake, rx) = std::sync::mpsc::sync_channel(1);
        std::thread::spawn(move || {
            let mut seen = None;
            let mut revision = 0;
            loop {
                let generation = worker.invalidated.load(Ordering::Acquire);
                let before = stamp();
                if seen != Some((generation, before)) {
                    let index = std::sync::Arc::new(scan());
                    // An install or directory change during the scan makes that pass obsolete. Keep the last
                    // finished snapshot visible and immediately scan again, even if the wake channel was full.
                    if generation != worker.invalidated.load(Ordering::Acquire) || before != stamp() {
                        continue;
                    }
                    revision += 1;
                    let old = {
                        let mut published = worker.published.lock().unwrap_or_else(|e| e.into_inner());
                        std::mem::replace(&mut *published, IndexSnapshot { index, revision })
                    };
                    drop(old);
                    seen = Some((generation, before));
                    notify();
                }
                match rx.recv_timeout(Duration::from_secs(1)) {
                    Err(std::sync::mpsc::RecvTimeoutError::Disconnected) => break,
                    Ok(()) | Err(std::sync::mpsc::RecvTimeoutError::Timeout) => {}
                }
            }
        });
        Self { state, wake }
    }

    fn read(&self, last: &mut IndexSnapshot) -> IndexSnapshot {
        match self.state.published.try_lock() {
            Ok(published) => *last = published.clone(),
            Err(std::sync::TryLockError::Poisoned(e)) => *last = e.into_inner().clone(),
            Err(std::sync::TryLockError::WouldBlock) => {}
        }
        last.clone()
    }

    fn invalidate(&self) {
        self.state.invalidated.fetch_add(1, std::sync::atomic::Ordering::Release);
        let _ = self.wake.try_send(());
    }
}

static INDEX: std::sync::OnceLock<IndexCache> = std::sync::OnceLock::new();
static INDEX_NOTIFY: std::sync::OnceLock<std::sync::Arc<dyn Fn() + Send + Sync>> = std::sync::OnceLock::new();

thread_local! {
    // Even the brief publication exchange must not hold up a paint: keep this thread's last finished Arc.
    static LAST_INDEX: std::cell::RefCell<IndexSnapshot> = std::cell::RefCell::new(IndexSnapshot::default());
}

fn index_cache() -> &'static IndexCache {
    INDEX.get_or_init(|| IndexCache::start(
        || std::fs::metadata(PORTS_DIR).and_then(|m| m.modified()).ok(),
        || scan_installed(Path::new(PORTS_DIR)),
        || { if let Some(notify) = INDEX_NOTIFY.get() { notify(); } },
    ))
}

/// Register the event-loop wake before starting the index worker. Called once during UI startup; each completed
/// refresh asks the UI to discard its port-art caches and repaint. The callback runs without any index lock.
pub fn start_index(notify: impl Fn() + Send + Sync + 'static) {
    let _ = INDEX_NOTIFY.set(std::sync::Arc::new(notify));
    let _ = index_cache();
    // A caller may have looked up port art before startup registered its callback.
    if let Some(notify) = INDEX_NOTIFY.get() { notify(); }
}

fn index_snapshot() -> IndexSnapshot {
    let cache = index_cache();
    LAST_INDEX.with(|last| cache.read(&mut last.borrow_mut()))
}

fn installed_index() -> Index {
    index_snapshot().index
}

/// The last finished index's revision, zero until the first scan finishes. Art caches can discard results from an
/// earlier revision; reading this never waits for a scan or touches the card.
pub fn installed_revision() -> u64 {
    index_snapshot().revision
}

/// Ask the worker to refresh after an install, update or removal. Keep the previous snapshot while it reads files
/// inside the ports' folders (these changes do not always touch the parent directory's modification time).
pub fn forget() {
    if let Some(cache) = INDEX.get() {
        cache.invalidate();
    }
}

/// The installed port that `launcher` ("Animal Kart.sh") starts.
pub fn installed_of(launcher: &str) -> Option<Installed> {
    installed_index().get(launcher).cloned()
}

/// Pictures of a port for the shelf's box and spine colour, best first (its cover, its screenshot), by the port.json of the
/// installed port. Without one (a hand-made port), `<launcher>/screenshot.jpg` as before.
pub fn launcher_images(launcher: &str) -> Vec<PathBuf> {
    let mut out = installed_index().get(launcher).map(|i| i.images.clone()).unwrap_or_default();
    let dir = Path::new(PORTS_DIR).join(launcher.trim_end_matches(".sh"));
    out.extend(["screenshot.jpg", "screenshot.png", "cover.png", "cover.jpg"].iter().map(|f| dir.join(f)));
    out
}

/// The catalogue's checksums by port name, for the shelf's cards and the update notes: read from the cached
/// `ports.json` on a thread at the start ([`load_versions`]) and refreshed when the browser loads the catalogue.
static VERSIONS: std::sync::Mutex<Option<std::collections::HashMap<String, String>>> = std::sync::Mutex::new(None);

/// Remembers the catalogue's versions (md5 by port name).
pub fn note_versions(ports: &[Port]) {
    // A port listed only for removal has no update to announce on the shelf either (the browser offers none).
    let map = ports.iter().filter(|p| !p.md5.is_empty() && !p.remove_only).map(|p| (p.name.clone(), p.md5.clone())).collect();
    *VERSIONS.lock().unwrap_or_else(|e| e.into_inner()) = Some(map);
}

/// Reads the cached catalogue (never downloads) on a thread of its own, once pocket-ui is up.
pub fn load_versions(data_dir: &Path) {
    let cache = data_dir.join("ports.json");
    std::thread::spawn(move || {
        if let Ok(bytes) = std::fs::read(cache) {
            note_versions(&parse_catalog(&bytes));
        }
    });
}

/// Whether the catalogue has a newer version than the one installed: both checksums known and different. An unknown one
/// (a catalogue not read yet, a port.json PortMaster did not write) is never an update: the note is quiet and sure.
pub fn newer(installed_md5: Option<&str>, catalogue_md5: Option<&str>) -> bool {
    matches!((installed_md5, catalogue_md5), (Some(a), Some(b)) if !a.is_empty() && !b.is_empty() && a != b)
}

/// An update is waiting for the installed port that `launcher` starts.
pub fn update_waiting(launcher: &str) -> bool {
    let Some(inst) = installed_of(launcher) else { return false };
    let versions = VERSIONS.lock().unwrap_or_else(|e| e.into_inner());
    newer(inst.md5.as_deref(), versions.as_ref().and_then(|v| v.get(&inst.name)).map(String::as_str))
}

/// An update is waiting for `port` (the catalogue's entry) next to what is installed.
pub fn update_available(port: &Port) -> bool {
    installed_of(&port.launcher).is_some_and(|i| i.name == port.name && newer(i.md5.as_deref(), Some(&port.md5)))
}

/// PortMaster needs its setup when it isn't unpacked yet, or when its helpers can't run. PortMaster's own
/// GUI makes everything in its folder executable each time it opens (`chmod -R +x .` in PortMaster.sh);
/// pocket-ui never opens that GUI, so without this a port starts but `gptokeyb` doesn't, and every port that
/// reads the keyboard (Celeste Classic, 2048, ...) gets no controls.
fn needs_setup(pm_dir: &Path) -> bool {
    use std::os::unix::fs::PermissionsExt;
    let runnable = |name: &str| std::fs::metadata(pm_dir.join(name)).is_ok_and(|m| m.permissions().mode() & 0o111 != 0);
    !pm_dir.join("harbourmaster").exists() || !runnable("gptokeyb")
}

/// Unpacks PortMaster or repairs it when needed (see `needs_setup`); cheap when nothing is to do.
/// Called before PortMaster installs and before a port starts.
pub fn ensure_ready() -> Result<(), String> {
    if !can_start() {
        return Err(CANT_START.into());
    }
    if card_standalone() {
        return if runtime_status()? == RuntimeStatus::Ready { Ok(()) } else { Err("Get PortMaster in Extras first.".into()) };
    }
    if needs_setup(Path::new(PM_DIR)) {
        // This mirrors ROCKNIX's start_portmaster.sh without the GUI.
        let ok = Command::new("sh").arg("/storage/pocket-ui/portmaster-setup.sh").status().is_ok_and(|s| s.success());
        if !ok {
            return Err("Couldn't prepare PortMaster.".into());
        }
    }
    Ok(())
}

fn harbourmaster_report(args: &[&str], report: Option<&DownloadReporter>, cancel: &DownloadCancel) -> Result<(), String> {
    ensure_ready()?;
    let mut command = harbourmaster_command(args, card_standalone(), &helper_path());
    let out = output_with_progress(&mut command, report.unwrap_or(&|_| {}), cancel).map_err(|e| e.to_string())?;
    command_result(&format!("harbourmaster {}", args.join(" ")), out)
}

fn harbourmaster_command(args: &[&str], trimui: bool, helper: &Path) -> Command {
    let mut command = if trimui {
        helper_command(helper, "harbourmaster")
    } else {
        let mut command = Command::new("python3");
        command.arg("harbourmaster").current_dir(PM_DIR).env("HOME", "/storage");
        command
    };
    command.args(["--quiet", "--no-colour"]);
    // A freshly downloaded TrimUI runtime has no source metadata yet. Let PortMaster fetch it.
    if !trimui { command.arg("--no-check"); }
    command.args(args);
    command
}

/// A failed PortMaster step, as the player reads it: never a raw line such as "Error null", a Python log line or a
/// traceback fragment (RG Rotate, 01.12.2026: "Celeste 64: Error null", the retry by hand installed it). `what` names the
/// command for pocket-ui's log ("harbourmaster install celeste64.zip"), which gets its exit and last output lines.
fn command_result(what: &str, out: std::process::Output) -> Result<(), String> {
    if out.status.success() { return Ok(()); }
    let stderr = String::from_utf8_lossy(&out.stderr);
    let stdout = String::from_utf8_lossy(&out.stdout);
    for line in failure_log(what, &out.status, &stderr, &stdout) { println!("{line}"); }
    Err(failure_message(&stderr, &stdout))
}

/// Shown when PortMaster's own words say nothing a player can act on.
pub const PORTMASTER_FAILED: &str = "PortMaster couldn't finish. Try again.";
/// Shown when the output names a network timeout or a dropped connection.
pub const PORTMASTER_OFFLINE: &str = "Download didn't finish. Check Wi-Fi and try again.";
/// Output lines a failure leaves in pocket-ui's log, per stream.
const LOG_TAIL: usize = 8;

/// The command's output lines, without empty ones; a progress bar's carriage returns split lines too.
fn output_lines(text: &str) -> impl DoubleEndedIterator<Item = &str> {
    text.split(['\n', '\r']).map(str::trim).filter(|l| !l.is_empty())
}

/// For pocket-ui's log: one line with the command and its exit, then the last lines of each stream, cut to their end
/// (a log line from PortMaster runs to 400 characters). Only the output: never the environment.
fn failure_log(what: &str, status: &std::process::ExitStatus, stderr: &str, stdout: &str) -> Vec<String> {
    use std::os::unix::process::ExitStatusExt;
    let exit = match (status.code(), status.signal()) {
        (Some(code), _) => format!("exit {code}"),
        (None, Some(signal)) => format!("signal {signal}"),
        _ => "exit unknown".into(),
    };
    let mut log = vec![format!("ports: {what} failed: {exit}")];
    for (name, text) in [("stdout", stdout), ("stderr", stderr)] {
        let lines: Vec<&str> = output_lines(text).rev().take(LOG_TAIL).collect();
        for line in lines.into_iter().rev() {
            let line = redact_urls(line);
            let chars = line.chars().count();
            let line = if chars > 240 { format!("…{}", line.chars().skip(chars - 240).collect::<String>()) } else { line };
            log.push(format!("ports:   {name}| {line}"));
        }
    }
    log
}

/// A log line without what in a web address could be a credential: no "user:password@" after "://", no query
/// ("?token=…", also on the path alone that urllib3 prints: "with url: /pm.zip?token=…").
fn redact_urls(line: &str) -> String {
    let stop = |c: char| c.is_whitespace() || "'\"<>()".contains(c);
    let mut out = String::new();
    let mut rest = line;
    loop {
        let scheme = rest.find("://");
        let query = rest.find('?');
        match (scheme, query) {
            (Some(at), q) if q.is_none_or(|q| at < q) => {
                out.push_str(&rest[..at + 3]);
                let tail = &rest[at + 3..];
                let authority = tail.find(|c: char| stop(c) || "/?#".contains(c)).unwrap_or(tail.len());
                rest = tail[..authority].rfind('@').map_or(tail, |user| &tail[user + 1..]);
            }
            (_, Some(q)) => {
                let tail = &rest[q + 1..];
                let end = tail.find(stop).unwrap_or(tail.len());
                out.push_str(&rest[..q]);
                if tail[..end].contains('=') { out.push_str("?…"); } else { out.push('?'); out.push_str(&tail[..end]); }
                rest = &tail[end..];
            }
            _ => break,
        }
    }
    out.push_str(rest);
    out
}

/// What the player reads for a failed command: the space it needs, a retry hint when the network failed, the last line
/// when it is readable, else `PORTMASTER_FAILED`.
fn failure_message(stderr: &str, stdout: &str) -> String {
    for line in stderr.lines().chain(stdout.lines()) {
        if let Some(rest) = line.strip_prefix("PORTMASTER_SPACE|") {
            let mut fields = rest.split('|');
            if let (Some(needed), Some(available), None) = (fields.next(), fields.next(), fields.next()) {
                if let (Ok(needed), Ok(available)) = (needed.parse::<u64>(), available.parse::<u64>()) {
                    return format!("Not enough space on the SD card: {} MiB free, {} MiB needed.", available / 1024, needed.div_ceil(1024));
                }
            }
        }
    }
    // Last written first: the helper's own reason goes to stderr.
    // A timeout further up may be one PortMaster got over (its Multiverse list, 01.12.2026): a readable reason at the
    // end is the real one.
    let tail: Vec<&str> = output_lines(stderr).rev().chain(output_lines(stdout).rev()).collect();
    match tail.first() {
        Some(last) if network_failure(last) => PORTMASTER_OFFLINE.into(),
        Some(last) if !meaningless(last) => last.to_string(),
        Some(last) if exception_reason(last).is_some() => exception_reason(last).unwrap_or_default().into(),
        Some(_) if tail.iter().any(|l| network_failure(l)) => PORTMASTER_OFFLINE.into(),
        Some(_) => PORTMASTER_FAILED.into(),
        None => PORTMASTER_FAILED.into(),
    }
}

/// The sentence of a Python exception line when it is one ("ValueError: Archive contains a name unsupported by
/// FAT/exFAT." from the Brick's extractor), not a repr ("KeyError: 'celeste64.zip'", "HTTPSConnectionPool(host=…").
fn exception_reason(line: &str) -> Option<&str> {
    let (name, reason) = line.trim().split_once(": ")?;
    let reason = reason.trim();
    (python_exception(name) && reason.starts_with(|c: char| c.is_ascii_uppercase()) && reason.contains(' ')
        && !reason.contains(['(', '<', '=', '[', '{']) && !meaningless(reason)).then_some(reason)
}

/// "KeyError", "zipfile.BadZipFile", "requests.exceptions.ReadTimeout": the name in front of a Python exception's text.
fn python_exception(name: &str) -> bool {
    name != "Error" && !name.is_empty() && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '.')
        && (["Error", "Exception", "Exit", "Interrupt", "Warning"].iter().any(|end| name.ends_with(end))
            || name.rsplit_once('.').is_some_and(|(_, class)| class.starts_with(|c: char| c.is_ascii_uppercase())))
}

/// A timeout, a refused or dropped connection or a name that didn't resolve, as Python's urllib3/requests or curl
/// word it (curl's exit codes 6, 7, 28, 35 and 56).
fn network_failure(line: &str) -> bool {
    const MARKS: [&str; 11] = ["connecttimeout", "readtimeout", "max retries exceeded", "connection refused", "connection reset",
        "connection aborted", "name or service not known", "temporary failure in name resolution", "network is unreachable",
        "could not resolve host", "failed to establish a new connection"];
    let lower = line.to_ascii_lowercase();
    if MARKS.iter().any(|m| lower.contains(m)) { return true; }
    lower.contains("curl") && ["6", "7", "28", "35", "56"].iter().any(|code| {
        lower.contains(&format!("({code})")) || ["exit ", "exit code ", "exit status ", "exited with "].iter().any(|p| {
            lower.split(p).skip(1).any(|after| after.split(|c: char| !c.is_ascii_digit()).next() == Some(code))
        })
    })
}

/// A line that tells the player nothing: empty words ("Error null", "None", "..."), a progress bar, a Python log line
/// ("2026-12-01 22:19:16.061 | ERROR    | harbourmaster.util:fetch:63 - …") or a piece of a traceback.
fn meaningless(line: &str) -> bool {
    let line = line.trim();
    let words = line.strip_prefix("Error").or_else(|| line.strip_prefix("error")).or_else(|| line.strip_prefix("ERROR")).unwrap_or(line);
    let core = words.trim_matches(|c: char| !c.is_alphanumeric());
    if core.is_empty() || ["null", "none", "nil", "undefined", "unknown", "error", "nan"].contains(&core.to_ascii_lowercase().as_str()) {
        return true;
    }
    let mut fields = line.split(" | ");
    let log_line = fields.next().is_some_and(|stamp| stamp.starts_with(|c: char| c.is_ascii_digit()))
        && fields.next().is_some_and(|level| ["TRACE", "DEBUG", "INFO", "SUCCESS", "WARNING", "ERROR", "CRITICAL"].contains(&level.trim()));
    // "Traceback (most recent call last):", `File "…", line 12, in fetch`, "KeyError: 'x'", "zipfile.BadZipFile: …".
    let exception = line.split_once(':').is_some_and(|(name, _)| python_exception(name));
    // "[####      ] - 101.66 KB / 31.14 MB"
    let progress_bar = line.strip_prefix('[').and_then(|rest| rest.split_once(']')).is_some_and(|(bar, _)| bar.chars().all(|c| " #=->|.*".contains(c)));
    log_line || exception || progress_bar || line.starts_with("Traceback") || line.starts_with("File \"") || line.starts_with('^')
}

pub fn install(port: &Port) -> Result<(), String> {
    install_with_progress(port, &|_| {})
}

pub fn install_with_progress(port: &Port, report: &DownloadReporter) -> Result<(), String> {
    install_with_cancel(port, report, &DownloadCancel::new())
}

pub fn install_with_cancel(port: &Port, report: &DownloadReporter, cancel: &DownloadCancel) -> Result<(), String> {
    forget();
    let result = harbourmaster_report(&["install", &port.name], Some(report), cancel);
    forget();
    result?;
    if installed(port) { Ok(()) } else { Err("PortMaster finished, but the game is missing.".into()) }
}

/// Installs a game's zip from the card (`ports_card`): harbourmaster takes a file by its full path and needs no network
/// for it. It answers 0 also when it put nothing in place: the caller looks for the port's script afterwards.
pub fn install_file(zip: &Path) -> Result<(), String> {
    let zip = std::fs::canonicalize(zip).map_err(|e| e.to_string())?;
    forget();
    let result = harbourmaster_report(&["install", &zip.to_string_lossy()], None, &DownloadCancel::new());
    forget();
    result
}

pub fn uninstall(port: &Port) -> Result<(), String> {
    uninstall_with_cancel(port, &DownloadCancel::new())
}

pub fn uninstall_with_cancel(port: &Port, cancel: &DownloadCancel) -> Result<(), String> {
    let result = harbourmaster_report(&uninstall_args(port), None, cancel);
    forget();
    result
}

/// harbourmaster knows installed ports by their full catalog name ("cceleste.zip", from the port's
/// port.json); without ".zip" it answers "Unknown port".
fn uninstall_args(port: &Port) -> [&str; 2] {
    ["uninstall", &port.name]
}

/// "83 KB", "12 MB", "1.4 GB".
pub fn size_label(bytes: u64) -> String {
    match bytes {
        0..=1_048_575 => format!("{} KB", (bytes / 1024).max(1)),
        1_048_576..=1_073_741_823 => format!("{} MB", bytes / 1_048_576),
        _ => format!("{:.1} GB", bytes as f64 / 1_073_741_824.0),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    /// PortMaster is offered only where a game from it could start.
    #[cfg(all(feature = "brick", target_os = "linux"))]
    #[test]
    fn offered_per_host() {
        crate::paperplane::check_hosts(|h| {
            assert_eq!(offered(), h != "paperplane");
            assert_eq!(baseos_standalone(), h == "baseos");
            assert_eq!(card_standalone(), matches!(h, "baseos" | "brick-card"));
        });
    }

    #[test]
    fn trimui_catalog_does_not_offer_games_without_their_controls_or_graphics() {
        let entries = [
            ("Puzzle", "aarch64", r#"[]"#),
            ("DualStick", "aarch64", r#"["analog_2"]"#),
            ("DesktopGL", "aarch64", r#"["opengl"]"#),
            ("Vulkan", "aarch64", r#"["vulkan"]"#),
            ("KeyboardOrPad", "aarch64", r#"["touch|analog_0", "!opengl"]"#),
            ("X86", "x86_64", r#"[]"#),
        ];
        let entries: Vec<_> = entries.iter().map(|(name, arch, reqs)| format!(
            r#""{name}.zip":{{"name":"{name}.zip","items":["{name}.sh","{name}"],"attr":{{"title":"{name}","arch":["{arch}"],"reqs":{reqs}}},"source":{{}}}}"#
        )).collect();
        let json = format!(r#"{{"ports":{{{}}}}}"#, entries.join(","));
        let brick = parse_catalog_for(json.as_bytes(), Some(&["aarch64", "analog_0"]));
        assert_eq!(brick.iter().map(|p| p.title.as_str()).collect::<Vec<_>>(), ["KeyboardOrPad", "Puzzle"]);
        let sticks = parse_catalog_for(json.as_bytes(), Some(&["aarch64", "analog_0", "analog_1", "analog_2"]));
        assert_eq!(sticks.iter().map(|p| p.title.as_str()).collect::<Vec<_>>(), ["DualStick", "KeyboardOrPad", "Puzzle"]);
    }

    /// An ALSA config without its comments: a commented-out block must not count as defined.
    fn alsa_uncommented(config: &str) -> String {
        config.lines().map(|line| line.split('#').next().unwrap_or("")).collect::<Vec<_>>().join("\n")
    }
    /// The `pcm.<name> { … }` block of an ALSA config, and the PCM it sends its sound to.
    fn alsa_pcm<'a>(config: &'a str, name: &str) -> Option<&'a str> {
        let start = config.find(&format!("pcm.{name} {{"))?;
        let body = &config[start..];
        let mut depth = 0;
        for (i, c) in body.char_indices() {
            match c {
                '{' => depth += 1,
                '}' => { depth -= 1; if depth == 0 { return Some(&body[..=i]); } }
                _ => {}
            }
        }
        None
    }
    /// Where a block sends its playback: an asym's `playback.pcm`, else its `slave.pcm`.
    fn alsa_slave(block: &str) -> Option<&str> {
        let key = if block.contains("playback.pcm") { "playback.pcm" } else { "slave.pcm" };
        let rest = &block[block.find(key)? + key.len()..];
        rest.trim_start().strip_prefix('"')?.split('"').next()
    }
    /// Follows `slave.pcm` from `name` to the dmix that finally opens the chip, and returns that block.
    fn alsa_mixer<'a>(config: &'a str, name: &str) -> Option<&'a str> {
        let mut name = name.to_string();
        for _ in 0..8 {
            let block = alsa_pcm(config, &name)?;
            if block.contains("type dmix") { return Some(block); }
            name = alsa_slave(block)?.to_string();
        }
        None
    }

    /// 29.11.2026 on a stock Brick: every port was silent. pocket-ui and pocket-core play to "pipewire", a dmix on the chip;
    /// ports play to ALSA's "default", and the firmware's default is another dmix on the same chip, which then can't open it
    /// ("Device or resource busy"). Nothing checked which mixer a program other than ours reaches. A port reaches the very
    /// same mixer as pocket-ui through the port root's /etc/asound.conf (whatever HOME its script sets) and, with the card's
    /// HOME, through .asoundrc too; dmix clients sharing an ipc_key must agree on every slave setting.
    #[test]
    fn trimui_ports_play_through_the_same_mixer_as_pocket_ui() {
        let card = alsa_uncommented(include_str!("../deploy/brick/asoundrc"));
        let ours = alsa_mixer(&card, "pipewire").expect("pocket-ui's \"pipewire\" ends in a dmix on the chip");
        assert!(ours.contains("ipc_key 2121") && ours.contains("hw:audiocodec,0"), "{ours}");
        let session = alsa_uncommented(include_str!("../deploy/brick/portmaster/asound.conf"));
        for (file, config) in [("asoundrc", &card), ("portmaster/asound.conf", &session)] {
            let ports = alsa_mixer(config, "!default").unwrap_or_else(|| panic!("{file}: ALSA's default must not be left to the firmware"));
            assert_eq!(ports, ours, "{file}: a port's sound must join pocket-ui's mixer, not open a second one on the busy chip");
        }
        let disabled = alsa_uncommented(&include_str!("../deploy/brick/portmaster/asound.conf").replace("pcm.!default", "# pcm.!default"));
        assert!(alsa_mixer(&disabled, "!default").is_none(), "a commented-out default is no default");
        for config in [&card, &session] {
            // playback.pcm/capture.pcm mean something only in an asym; ALSA refuses them in another type.
            assert!(alsa_pcm(config, "!default").is_some_and(|b| b.contains("type asym") && b.contains("capture.pcm")), "recording keeps a device: {config}");
        }
    }

    #[test]
    fn trimui_catalog_leaves_out_ports_that_need_a_compositor() {
        let json = br#"{"ports":{
            "plain.zip":{"name":"plain.zip","items":["Plain.sh","plain"],"attr":{"title":"Plain","arch":["aarch64"],"runtime":[]},"source":{}},
            "mono.zip":{"name":"mono.zip","items":["Mono.sh","mono"],"attr":{"title":"Mono","arch":["aarch64"],"runtime":["mono-6.12.0.122-aarch64.squashfs"]},"source":{}},
            "alex4.zip":{"name":"alex4.zip","items":["Alex.sh","alex4"],"attr":{"title":"Alex","arch":["aarch64"],"runtime":["weston_pkg_0.2"]},"source":{}},
            "spd.zip":{"name":"spd.zip","items":["SPD.sh","spd"],"attr":{"title":"SPD","arch":["aarch64"],"runtime":["weston_pkg_0.2.squashfs","zulu17.54.21-ca-jre17.0.13-linux.squashfs"]},"source":{}},
            "one.zip":{"name":"one.zip","items":["One.sh","one"],"attr":{"title":"One","arch":["aarch64"],"runtime":"weston_pkg_0.2.squashfs"},"source":{}}
        }}"#;
        let brick = parse_catalog_for(json, Some(&["aarch64", "analog_0"]));
        assert_eq!(brick.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["mono.zip", "plain.zip"]);
        assert_eq!(parse_catalog_for(json, None).len(), 5, "ROCKNIX runs Westonpack ports; its catalogue keeps them");
        let installed = parse_catalog_with(json, Some(&["aarch64", "analog_0"]), (2, 33), &|launcher| launcher == "Alex.sh");
        assert_eq!(installed.iter().map(|p| (p.name.as_str(), p.remove_only)).collect::<Vec<_>>(),
            [("alex4.zip", true), ("mono.zip", false), ("plain.zip", false)],
            "one installed before the update stays listed, so Remove still takes its whole folder away");
        assert!(parse_catalog_for(json, None).iter().all(|p| !p.remove_only), "ROCKNIX installs and updates them");
    }

    #[test]
    fn trimui_catalog_leaves_out_ports_that_need_retroarch() {
        let json = br#"{"ports":{
            "2048.zip":{"name":"2048.zip","items":["2048.sh","2048/"],"attr":{"title":"2048","arch":["aarch64"],"rtr":true},"source":{}},
            "quake.zip":{"name":"quake.zip","items":["Quake.sh","quake/"],"attr":{"title":"Quake 1","arch":["aarch64"],"rtr":true},"source":{}},
            "2048plus.zip":{"name":"2048plus.zip","items":["2048 Plus.sh","2048plus/"],"attr":{"title":"2048 Plus","arch":["aarch64"],"rtr":true},"source":{}}
        }}"#;
        let brick = parse_catalog_for(json, Some(&["aarch64", "analog_0"]));
        assert_eq!(brick.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["2048plus.zip"], "a native port of a similar name stays");
        assert_eq!(parse_catalog_for(json, None).len(), 3, "ROCKNIX has RetroArch");
        let installed = parse_catalog_with(json, Some(&["aarch64", "analog_0"]), (2, 33), &|launcher| launcher == "2048.sh");
        assert!(installed.iter().any(|p| p.name == "2048.zip" && p.remove_only), "one already installed can still be removed");
    }

    #[test]
    fn trimui_catalog_rejects_ports_that_need_a_newer_c_library() {
        let json = br#"{"ports":{
            "old.zip":{"name":"old.zip","items":["old.sh","old"],"attr":{"title":"Old", "arch":["aarch64"],"reqs":null,"min_glibc":"2.33"},"source":{}},
            "new.zip":{"name":"new.zip","items":["new.sh","new"],"attr":{"title":"New", "arch":["aarch64"],"reqs":{},"min_glibc":"2.34"},"source":{}}
        }}"#;
        let ports = parse_catalog_for(json, Some(&["aarch64"]));
        assert_eq!(ports.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["old.zip"]);
        assert_eq!(parse_catalog_for(json, None).len(), 2, "existing ROCKNIX behaviour stays available");
    }

    #[test]
    fn trimui_starts_the_helper_with_the_literal_launcher_and_keeps_bootstrap_out_of_the_ui() {
        let dir = TestDir::new("port-launch");
        let helper = dir.join("helper.sh");
        let marker = dir.join("called");
        std::fs::write(&helper, format!("#!/bin/sh\nprintf '%s\\n' \"$@\" > '{}'\n", marker.display())).unwrap();
        let launcher = Path::new("/storage/roms/ports/A game;$(exit 42).sh");
        let mut command = launch_command(&helper, launcher);
        assert!(!marker.exists(), "constructing the game command never starts a download on the UI thread");
        assert!(command.status().unwrap().success());
        assert_eq!(std::fs::read_to_string(marker).unwrap(), format!("run\n{}\n", launcher.display()));
    }

    #[test]
    fn a_fresh_trimui_runtime_can_refresh_metadata_before_its_first_game_install() {
        let dir = TestDir::new("pm-first-install");
        let helper = dir.join("helper.sh");
        std::fs::write(&helper, "#!/bin/sh\nfor arg do [ \"$arg\" != --no-check ] || exit 42; done\nprintf '%s\\n' \"$@\"\n").unwrap();
        let output = harbourmaster_command(&["install", "2048.zip"], true, &helper).output().unwrap();
        assert!(output.status.success(), "source refresh must be enabled when the runtime has no cached port metadata");
        let args = String::from_utf8(output.stdout).unwrap();
        assert!(args.contains("install\n2048.zip\n"));
        assert!(harbourmaster_command(&["install", "2048.zip"], false, &helper).get_args().any(|a| a == "--no-check"), "the existing ROCKNIX path stays available");
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn portmaster_lifetime_child_process() {
        let Some(helper) = std::env::var_os("POCKETUI_TEST_PM_LIFETIME_HELPER") else { return; };
        let _ = output_with_progress_using(&mut helper_command(Path::new(&helper), "ensure"), &|_| {}, &DownloadCancel::new(), &|| false);
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn killing_the_ui_process_stops_its_portmaster_helper_with_a_checkpoint() {
        let dir = TestDir::new("pm-parent-death");
        let helper = dir.join("helper.sh");
        let pid = dir.join("helper.pid");
        let ready = dir.join("ready");
        let checkpoint = dir.join("checkpoint");
        std::fs::write(&helper, format!("#!/bin/sh\ntrap 'printf checkpoint > \"{}\"; exit 0' TERM\nprintf '%s' \"$$\" > \"{}\"\ntouch \"{}\"\ni=0; while [ \"$i\" -lt 200 ]; do sleep 0.05; i=$((i+1)); done\n", checkpoint.display(), pid.display(), ready.display())).unwrap();
        struct Owner { child: std::process::Child, pid: PathBuf, helper: PathBuf }
        impl Drop for Owner {
            fn drop(&mut self) {
                let _ = self.child.kill(); let _ = self.child.wait();
                if let Some(pid) = std::fs::read_to_string(&self.pid).ok().and_then(|p| p.parse::<i32>().ok()) {
                    let owned = || std::fs::read_to_string(format!("/proc/{pid}/cmdline")).is_ok_and(|args| args.contains(self.helper.to_str().unwrap()));
                    if owned() { unsafe { libc::kill(pid, libc::SIGTERM); } }
                    for _ in 0..100 { if !owned() { break; } std::thread::sleep(Duration::from_millis(10)); }
                }
            }
        }
        let log = std::fs::File::create(dir.join("ui-child.log")).unwrap();
        let child = Command::new(std::env::current_exe().unwrap()).args(["portmaster_lifetime_child_process", "--nocapture", "--test-threads=1"])
            .env("POCKETUI_TEST_PM_LIFETIME_HELPER", &helper).stdout(log.try_clone().unwrap()).stderr(log).spawn().unwrap();
        let mut owner = Owner { child, pid, helper };
        let limit = std::time::Instant::now() + crate::testutil::timeout(Duration::from_secs(5));
        while !ready.exists() && std::time::Instant::now() < limit { std::thread::sleep(Duration::from_millis(10)); }
        assert!(ready.exists(), "the child UI must really start the PortMaster helper: {}", std::fs::read_to_string(dir.join("ui-child.log")).unwrap_or_default());
        owner.child.kill().unwrap(); owner.child.wait().unwrap();
        let limit = std::time::Instant::now() + crate::testutil::timeout(Duration::from_secs(3));
        while !checkpoint.exists() && std::time::Instant::now() < limit { std::thread::sleep(Duration::from_millis(10)); }
        let checkpointed = checkpoint.exists();
        drop(owner); // Stop an orphan even when the regression fails against the old worker.
        assert!(checkpointed, "a crashed UI must send TERM to its owned helper so it can save its resumable checkpoint");
    }

    #[test]
    fn cancelling_a_portmaster_worker_waits_for_its_checkpoint_and_retry_keeps_it() {
        let dir = TestDir::new("pm-cancel");
        let partial = dir.join("partial");
        let finished = dir.join("finished");
        let helper = dir.join("helper.sh");
        std::fs::write(&helper, format!("#!/bin/sh\ntrap 'printf checkpoint > \"{}\"; exit 9' TERM\nprintf 'download|1|4' > \"$BRICK_PORTMASTER_PROGRESS\"\ni=0; while [ \"$i\" -lt 100 ]; do sleep 0.05; i=$((i+1)); done; exit 7\n", partial.display())).unwrap();
        let cancel = DownloadCancel::new();
        let request = cancel.clone();
        let out = output_with_progress_using(&mut helper_command(&helper, "ensure"), &move |_| request.cancel(), &cancel, &|| false);
        assert!(out.is_err(), "a cancelled download must not claim installation succeeded");
        assert_eq!(std::fs::read_to_string(&partial).unwrap(), "checkpoint", "return only after the child saved its resumable partial");
        std::fs::write(&helper, format!("#!/bin/sh\ntest -s \"{}\" || exit 7\nprintf resumed > \"{}\"\n", partial.display(), finished.display())).unwrap();
        let out = output_with_progress_using(&mut helper_command(&helper, "ensure"), &|_| {}, &DownloadCancel::new(), &|| false).unwrap();
        assert!(out.status.success());
        assert_eq!(std::fs::read_to_string(finished).unwrap(), "resumed");
    }

    #[test]
    fn portmaster_does_not_spawn_during_gameplay_or_after_immediate_cancel() {
        let dir = TestDir::new("pm-gameplay");
        let marker = dir.join("spawned");
        let helper = dir.join("helper.sh");
        std::fs::write(&helper, format!("#!/bin/sh\ntouch \"{}\"\n", marker.display())).unwrap();
        assert!(output_with_progress_using(&mut helper_command(&helper, "ensure"), &|_| {}, &DownloadCancel::new(), &|| true).is_err());
        let cancel = DownloadCancel::new();
        cancel.cancel();
        assert!(output_with_progress_using(&mut helper_command(&helper, "ensure"), &|_| {}, &cancel, &|| false).is_err());
        assert!(!marker.exists(), "gameplay and a B press before worker scheduling both prevent the helper from starting");
    }

    #[test]
    fn gameplay_start_stops_a_running_portmaster_download_without_pipe_deadlock() {
        use std::sync::atomic::{AtomicBool, Ordering};
        let dir = TestDir::new("pm-game-start");
        let checkpoint = dir.join("checkpoint");
        let helper = dir.join("helper.sh");
        std::fs::write(&helper, format!("#!/bin/sh\ntrap 'touch \"{}\"; exit 9' TERM\ni=0; while [ \"$i\" -lt 12000 ]; do echo lots-of-output; echo lots-of-error >&2; i=$((i+1)); done\nprintf 'download|1|4' > \"$BRICK_PORTMASTER_PROGRESS\"\ni=0; while [ \"$i\" -lt 100 ]; do sleep 0.05; i=$((i+1)); done; exit 7\n", checkpoint.display())).unwrap();
        let playing = std::sync::Arc::new(AtomicBool::new(false));
        let start = playing.clone();
        let out = output_with_progress_using(&mut helper_command(&helper, "ensure"), &move |_| start.store(true, Ordering::Release), &DownloadCancel::new(), &|| playing.load(Ordering::Acquire));
        assert!(out.is_err());
        assert!(checkpoint.exists(), "game launch gracefully stops an already running worker");
    }

    #[test]
    fn a_portmaster_job_waiting_for_an_optional_pack_can_be_cancelled_without_starting() {
        let dir = TestDir::new("pm-optional-lane");
        let helper = dir.join("helper.sh");
        let marker = dir.join("started");
        std::fs::write(&helper, format!("#!/bin/sh\ntouch \"{}\"\n", marker.display())).unwrap();
        let guard = crate::optional_data::lock(&DownloadCancel::new()).unwrap();
        let cancel = DownloadCancel::new();
        let request = cancel.clone();
        let (send, receive) = std::sync::mpsc::channel();
        let worker = std::thread::spawn(move || {
            let result = output_with_progress_using(&mut helper_command(&helper, "ensure"), &|_| {}, &request, &|| false);
            send.send(result.is_err()).unwrap();
        });
        // The lane stays occupied until the previous pack has checkpointed; B cancels this queued job.
        assert!(receive.recv_timeout(Duration::from_millis(200)).is_err(), "PortMaster must share the optional pack lane");
        cancel.cancel();
        assert!(receive.recv_timeout(crate::testutil::timeout(Duration::from_secs(3))).unwrap());
        assert!(!marker.exists(), "leaving the queued offer must never start its helper");
        drop(guard);
        worker.join().unwrap();
    }

    #[test]
    fn a_queued_portmaster_job_waits_until_the_first_checkpoint_finishes() {
        let dir = TestDir::new("pm-serial");
        let helper = dir.join("helper.sh");
        let second = dir.join("second.sh");
        let marker = dir.join("second-started");
        std::fs::write(&helper, "#!/bin/sh\ntrap 'exit 9' TERM\nprintf 'download|1|4' > \"$BRICK_PORTMASTER_PROGRESS\"\ni=0; while [ \"$i\" -lt 100 ]; do sleep 0.05; i=$((i+1)); done; exit 7\n").unwrap();
        std::fs::write(&second, format!("#!/bin/sh\ntouch \"{}\"\n", marker.display())).unwrap();
        let cancel = DownloadCancel::new();
        let first_cancel = cancel.clone();
        let (started, ready) = std::sync::mpsc::channel();
        let first = std::thread::spawn(move || output_with_progress_using(&mut helper_command(&helper, "ensure"), &move |_| { let _ = started.send(()); }, &first_cancel, &|| false));
        ready.recv_timeout(Duration::from_secs(3)).unwrap();
        let queued = std::thread::spawn(move || output_with_progress_using(&mut helper_command(&second, "ensure"), &|_| {}, &DownloadCancel::new(), &|| false));
        std::thread::sleep(Duration::from_millis(150));
        assert!(!marker.exists(), "a second job must not unpack or download beside the first");
        cancel.cancel();
        assert!(first.join().unwrap().is_err());
        assert!(queued.join().unwrap().unwrap().status.success());
        assert!(marker.exists());
    }

    #[test]
    fn a_download_without_content_length_still_reports_its_received_bytes() {
        let dir = TestDir::new("pm-unknown-total");
        let helper = dir.join("helper.sh");
        std::fs::write(&helper, "#!/bin/sh\nprintf 'downloading|16777216|0' > \"$BRICK_PORTMASTER_PROGRESS\"\n").unwrap();
        let seen = std::sync::Arc::new(std::sync::Mutex::new(None));
        let reported = seen.clone();
        let out = output_with_progress_using(&mut helper_command(&helper, "ensure"), &move |progress| *reported.lock().unwrap() = Some(progress), &DownloadCancel::new(), &|| false).unwrap();
        assert!(out.status.success());
        assert_eq!(*seen.lock().unwrap(), Some(DownloadProgress { stage: "downloading".into(), done: 16 << 20, total: 0 }), "the player's progress stays live even when the server omits its length");
    }

    #[test]
    fn cancelling_the_store_catalog_keeps_its_previous_cache_for_the_next_visit() {
        let dir = TestDir::new("pm-catalog-cancel");
        let cached = br#"{"ports":{}}"#;
        std::fs::write(dir.join("ports.json"), cached).unwrap();
        let cancel = DownloadCancel::new();
        cancel.cancel();
        assert!(catalog_with_cancel(&dir, &cancel).is_err());
        assert_eq!(std::fs::read(dir.join("ports.json")).unwrap(), cached);
        assert!(!dir.join("ports.part").exists());
    }

    #[test]
    fn optional_runtime_capacity_never_turns_bad_output_into_available_space() {
        assert_eq!(parse_runtime_space("needed_kib=716800 available_kib=102400\n"), Some(RuntimeSpace { needed_kib: 716800, available_kib: 102400 }));
        for text in ["", "needed_kib=716800", "needed_kib=716800 available_kib=-1", "needed_kib=0 available_kib=102400", "needed_kib=716800 available_kib=unknown"] {
            assert_eq!(parse_runtime_space(text), None, "the offer must not invent capacity: {text}");
        }
    }

    #[test]
    fn portmaster_space_error_keeps_readable_needed_and_available_sizes() {
        use std::os::unix::process::ExitStatusExt;
        let output = std::process::Output { status: std::process::ExitStatus::from_raw(256), stdout: Vec::new(), stderr: b"PORTMASTER_SPACE|716800|102400\nNot enough free space.\n".to_vec() };
        assert_eq!(command_result("runtime ensure", output), Err("Not enough space on the SD card: 100 MiB free, 700 MiB needed.".into()));
    }

    #[test]
    fn installer_errors_keep_the_helpers_reason() {
        let output = std::process::Output { status: { use std::os::unix::process::ExitStatusExt; std::process::ExitStatus::from_raw(256) }, stdout: b"Preparing...\n".to_vec(), stderr: b"Not enough card space.\n".to_vec() };
        assert_eq!(command_result("runtime ensure", output), Err("Not enough card space.".into()));
    }

    fn failed(stdout: &str, stderr: &str) -> std::process::Output {
        use std::os::unix::process::ExitStatusExt;
        std::process::Output { status: std::process::ExitStatus::from_raw(256), stdout: stdout.as_bytes().to_vec(), stderr: stderr.as_bytes().to_vec() }
    }

    /// harbourmaster's own words around a failed install (RG Rotate, 01.12.2026; the retry by hand, which worked, is
    /// where these lines come from).
    const HM_START: &str = "2026-12-01 22:18:27.316 | INFO     | harbourmaster.hardware:new_device_info:548 - {'name': 'ROCKNIX', 'version': '20260818', 'device': 'default'}\n\
Passed file validation.\n  - Done.\n - PortMaster Multiverse: Cache out of date.\n - Updating\n  - Fetching latest info\n  - Loading Ports.\n";
    const HM_TIMEOUT: &str = "2026-12-01 22:19:16.061 | ERROR    | harbourmaster.util:fetch:63 - Failed to download 'https://github.com/PortsMaster-MV/PortMaster-MV-New/releases/latest/download/ports.json': HTTPSConnectionPool(host='github.com', port=443): Max retries exceeded with url: /PortsMaster-MV/PortMaster-MV-New/releases/latest/download/ports.json (Caused by ConnectTimeoutError(<urllib3.connection.HTTPSConnection object at 0x30ebb790>, 'Connection to github.com timed out. (connect timeout=20)'))";

    #[test]
    fn a_meaningless_last_line_never_reaches_the_player() {
        // The RG Rotate's "Celeste 64: Error null".
        assert_eq!(command_result("harbourmaster install celeste64.zip", failed(HM_START, "Error null\n")), Err(PORTMASTER_FAILED.into()));
        for last in ["null", "None", "Error", "Error: None", "...", "2026-12-01 22:19:26.903 | ERROR    | harbourmaster.harbour:_install_port:1838 - None",
            "Traceback (most recent call last):", "  File \"/storage/roms/ports/PortMaster/pylibs/harbourmaster/harbour.py\", line 1838, in _install_port",
            "KeyError: 'celeste64.zip'", "urllib3.exceptions.SSLError: [SSL: CERTIFICATE_VERIFY_FAILED] certificate verify failed", "[####                                    ] - 3.05 MB / 31.14 MB"] {
            assert_eq!(failure_message(&format!("{last}\n"), HM_START), PORTMASTER_FAILED, "{last}");
        }
        assert_eq!(failure_message("", ""), PORTMASTER_FAILED, "no output at all");
    }

    #[test]
    fn a_network_timeout_asks_to_check_wi_fi_and_retry() {
        assert_eq!(command_result("harbourmaster install celeste64.zip", failed(HM_START, &format!("{HM_TIMEOUT}\n"))), Err(PORTMASTER_OFFLINE.into()));
        // The timeout further up, then a meaningless end.
        assert_eq!(failure_message(&format!("{HM_TIMEOUT}\n{}Error null\n", "2026-12-01 22:19:27.167 | DEBUG    | harbourmaster.harbour:_install_port:1918 - Extracting x\n".repeat(30)), HM_START), PORTMASTER_OFFLINE);
        for last in ["curl: (28) Operation timed out after 120001 milliseconds with 0 out of 0 bytes received", "curl: (6) Could not resolve host: github.com",
            "curl: (7) Failed to connect to github.com port 443 after 20001 ms: Connection refused", "curl: (35) OpenSSL SSL_connect: Connection reset by peer",
            "curl: (56) Recv failure: Connection reset by peer", "requests.exceptions.ReadTimeout: HTTPSConnectionPool(host='github.com', port=443): Read timed out.",
            "socket.gaierror: [Errno -3] Temporary failure in name resolution", "curl exited with 28"] {
            assert_eq!(failure_message(&format!("{last}\n"), ""), PORTMASTER_OFFLINE, "{last}");
        }
        assert_eq!(failure_message("curl: (22) The requested URL returned error: 404\n", ""), "curl: (22) The requested URL returned error: 404", "not a network failure");
    }

    #[test]
    fn a_readable_reason_stays_even_after_an_earlier_timeout() {
        // The Multiverse list timed out long before (harbourmaster goes on without it); the reason at the end is the real one.
        let stderr = format!("{HM_TIMEOUT}\n{}PortMaster: download checksum failed\n", "2026-12-01 22:19:27.167 | DEBUG    | harbourmaster.harbour:_install_port:1918 - Extracting x\n".repeat(30));
        assert_eq!(failure_message(&stderr, HM_START), "PortMaster: download checksum failed");
        assert_eq!(failure_message("Error: Unknown port celeste65.zip\n", ""), "Error: Unknown port celeste65.zip");
        // The timeout right before it changes nothing.
        assert_eq!(failure_message(&format!("{HM_TIMEOUT}\nPortMaster: download checksum failed\n"), ""), "PortMaster: download checksum failed");
        // A Python exception that is a sentence keeps the sentence.
        assert_eq!(failure_message("ValueError: Archive contains a name unsupported by FAT/exFAT.\n", ""), "Archive contains a name unsupported by FAT/exFAT.");
        assert_eq!(failure_message("zipfile.BadZipFile: File is not a zip file\n", HM_START), "File is not a zip file");
        assert_eq!(failure_message(&format!("{HM_TIMEOUT}\nValueError: Archive contains a name unsupported by FAT/exFAT.\n"), ""), "Archive contains a name unsupported by FAT/exFAT.");
    }

    #[test]
    fn a_failed_command_logs_its_exit_and_last_lines_without_the_environment() {
        let stderr = format!("{HM_START}{HM_TIMEOUT}\nError null\n");
        let log = failure_log("harbourmaster install celeste64.zip", &failed("", "").status, &stderr, "one\n\ntwo\r[###   ] - 1 MB / 2 MB\n");
        assert_eq!(log[0], "ports: harbourmaster install celeste64.zip failed: exit 1");
        assert_eq!(&log[1..4], ["ports:   stdout| one", "ports:   stdout| two", "ports:   stdout| [###   ] - 1 MB / 2 MB"]);
        let err: Vec<&String> = log.iter().filter(|l| l.starts_with("ports:   stderr| ")).collect();
        assert_eq!(err.len(), LOG_TAIL, "the last lines only");
        assert_eq!(err.last().unwrap().as_str(), "ports:   stderr| Error null");
        assert!(err.iter().any(|l| l.contains("ConnectTimeoutError") && l.chars().count() < 270), "a long line keeps its end: {err:?}");
        assert!(!log.iter().any(|l| l.contains("HOME=")), "never the environment");
        // Built here, so the leak scan finds no credential in the source: a made-up one in a web address.
        let made_up = ["curl: (22) https:", "//user", ":secret", "@example.com/pm.zip?token=abc failed\n"].concat();
        let log = failure_log("runtime ensure", &failed("", "").status, &made_up, "");
        assert_eq!(log[1], "ports:   stderr| curl: (22) https://example.com/pm.zip?… failed", "no credentials from a web address");
        assert_eq!(redact_urls(HM_TIMEOUT), HM_TIMEOUT, "a plain address stays");
        assert_eq!(redact_urls("Max retries exceeded with url: /pm.zip?token=demo (Caused by x)"), "Max retries exceeded with url: /pm.zip?… (Caused by x)");
        assert_eq!(redact_urls("https://example.com?next=a@b.c ok"), "https://example.com?… ok");
        assert_eq!(redact_urls("Is it ready? Yes. ü://"), "Is it ready? Yes. ü://");
    }

    #[test]
    fn the_new_portmaster_lines_are_translated_as_the_store_shows_them() {
        for message in [PORTMASTER_FAILED, PORTMASTER_OFFLINE] {
            for lang in crate::i18n::Lang::ALL.into_iter().filter(|l| *l != crate::i18n::Lang::En) {
                let table = lang.table().expect("a table");
                assert!(table.translate(message).is_some(), "{lang:?}: {message}");
            }
            // The store puts "{title}: " in front after translating it (`SetupEvent::PortDone`).
            let german = crate::i18n::tr_in(crate::i18n::Lang::De, message);
            assert!(!german.contains("Try again") && !german.contains("Check Wi-Fi") && !german.contains('—') && !german.contains('–'), "{german}");
        }
    }

    #[test]
    fn a_blocked_port_scan_keeps_the_last_snapshot_and_repeats_after_invalidation() {
        use std::sync::{mpsc, Arc};
        let (blocked, scanning) = mpsc::channel();
        let (release, released) = mpsc::channel();
        let (published, publications) = mpsc::channel();
        let mut pass = 0;
        let cache = Arc::new(IndexCache::start(
            || None,
            move || {
                pass += 1;
                if pass == 2 {
                    blocked.send(()).unwrap();
                    let _ = released.recv();
                }
                [("Game.sh".to_string(), Installed { md5: Some(pass.to_string()), ..Installed::default() })].into_iter().collect()
            },
            move || { let _ = published.send(()); },
        ));
        publications.recv_timeout(crate::testutil::timeout(Duration::from_secs(5))).unwrap();
        let mut last = IndexSnapshot::default();
        assert_eq!(cache.read(&mut last).index["Game.sh"].md5.as_deref(), Some("1"));
        cache.invalidate();
        scanning.recv_timeout(crate::testutil::timeout(Duration::from_secs(5))).unwrap();

        // A UI reader must finish while the scan is blocked, even during the brief publication exchange.
        let held = cache.state.published.lock().unwrap();
        let reader = cache.clone();
        let (read, result) = mpsc::channel();
        let thread = std::thread::spawn(move || { let _ = read.send(reader.read(&mut last)); });
        let snapshot = result.recv_timeout(crate::testutil::timeout(Duration::from_secs(2))).expect("index reads must never wait for the scan or publisher");
        assert_eq!(snapshot.index["Game.sh"].md5.as_deref(), Some("1"));
        drop(held);
        thread.join().unwrap();

        // Updating a port while an older pass reads it must cause another pass even when the root stamp stays the same.
        cache.invalidate();
        release.send(()).unwrap();
        publications.recv_timeout(crate::testutil::timeout(Duration::from_secs(5))).unwrap();
        let mut last = snapshot;
        let refreshed = cache.read(&mut last);
        assert_eq!(refreshed.index["Game.sh"].md5.as_deref(), Some("3"));
        assert_eq!(refreshed.revision, 2, "the obsolete second scan was never published");
    }

    #[test]
    fn directory_changes_refresh_the_port_index_without_an_install() {
        use std::sync::{atomic::{AtomicU64, Ordering}, mpsc, Arc};
        let directory_version = Arc::new(AtomicU64::new(0));
        let stamp = directory_version.clone();
        let (published, publications) = mpsc::channel();
        let mut pass = 0;
        let cache = IndexCache::start(
            move || Some(SystemTime::UNIX_EPOCH + Duration::from_secs(stamp.load(Ordering::Relaxed))),
            move || {
                pass += 1;
                [("Game.sh".to_string(), Installed { md5: Some(pass.to_string()), ..Installed::default() })].into_iter().collect()
            },
            move || { let _ = published.send(()); },
        );
        publications.recv_timeout(crate::testutil::timeout(Duration::from_secs(5))).unwrap();
        directory_version.store(1, Ordering::Relaxed);
        publications.recv_timeout(crate::testutil::timeout(Duration::from_secs(5))).expect("the worker must notice directory changes without forget");
        assert_eq!(cache.read(&mut IndexSnapshot::default()).index["Game.sh"].md5.as_deref(), Some("2"));
    }

    #[test]
    fn uninstall_names_the_port_as_harbourmaster_knows_it() {
        let port = Port { name: "cceleste.zip".into(), ..Port::default() };
        assert_eq!(uninstall_args(&port), ["uninstall", "cceleste.zip"]);
    }

    #[test]
    fn setup_is_needed_until_portmaster_is_unpacked_and_its_helpers_can_run() {
        use std::os::unix::fs::PermissionsExt;
        let dir = TestDir::new("pmsetup");
        assert!(needs_setup(&dir), "nothing unpacked");
        std::fs::write(dir.join("harbourmaster"), "#!/usr/bin/env python3").unwrap();
        std::fs::write(dir.join("gptokeyb"), "ELF").unwrap();
        std::fs::set_permissions(dir.join("gptokeyb"), std::fs::Permissions::from_mode(0o644)).unwrap();
        assert!(needs_setup(&dir), "gptokeyb as unpacked from PortMaster.zip: not executable");
        std::fs::set_permissions(dir.join("gptokeyb"), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert!(!needs_setup(&dir), "unpacked and runnable");
    }

    #[test]
    fn keeps_arm64_ports_and_marks_the_ones_that_need_game_files() {
        let json = br#"{"ports":{
            "2048.zip":{"name":"2048.zip","items":["2048.sh","2048/"],"attr":{"title":"2048","desc":"The 2048\n puzzle","genres":["puzzle"],"rtr":true,"arch":["aarch64"],"exp":false},"source":{"size":83788}},
            "sprout.zip":{"name":"sprout.zip","items":["SPROUT.sh","sprout"],"attr":{"title":"-SPROUT-","desc":"","inst":"Purchase the game from Steam. Download the game and place the game files in sprout/assets.","inst_md":null,"rtr":false,"arch":["aarch64"]},"source":{"size":8159843}},
            "bermuda_syndrome.zip":{"name":"bermuda_syndrome.zip","items":["bermuda/","Bermuda Syndrome.sh"],"attr":{"title":"Bermuda Syndrome","inst":null,"rtr":false,"arch":["aarch64"]},"source":{"size":1}},
            "beta.zip":{"name":"beta.zip","items":["Beta.sh","beta"],"attr":{"title":"Beta","rtr":false,"exp":true,"arch":["aarch64"]},"source":{"size":1}},
            "x86.zip":{"name":"x86.zip","items":["X.sh"],"attr":{"title":"X86","rtr":true,"arch":["x86_64"]},"source":{"size":1}}
        },"utils":{}}"#;
        let ports = parse_catalog(json);
        let names: Vec<&str> = ports.iter().map(|p| p.name.as_str()).collect();
        assert_eq!(names, ["sprout.zip", "2048.zip", "bermuda_syndrome.zip"], "by title; experimental and x86 left out");
        assert_eq!(ports[1].launcher, "2048.sh");
        assert_eq!(ports[1].dir, "2048");
        assert_eq!(ports[1].desc, "The 2048 puzzle");
        assert!(!ports[1].needs_files);
        assert!(ports[0].needs_files);
        assert_eq!(ports[0].dir, "sprout");
        assert_eq!(ports[0].instructions, "Purchase the game from Steam. Download the game and place the game files in sprout/assets.");
        assert_eq!((ports[2].dir.as_str(), ports[2].launcher.as_str(), ports[2].instructions.as_str()), ("bermuda", "Bermuda Syndrome.sh", ""));
        assert_eq!(size_label(83_788), "81 KB");
    }

    /// The real catalog, when one has been downloaded (`POCKETUI_PORTS_JSON=tmp/ports.json cargo test -- --ignored`):
    /// it still parses, and about half of the arm64 ports need the player's files.
    #[test]
    #[ignore = "requires downloaded POCKETUI_PORTS_JSON fixture"]
    fn the_real_catalog_parses_when_given() {
        let Some(path) = std::env::var_os("POCKETUI_PORTS_JSON") else { return };
        let ports = parse_catalog(&std::fs::read(path).unwrap());
        let own = ports.iter().filter(|p| p.needs_files).count();
        assert!(ports.len() > 900 && own > 400, "{} ports, {own} need files", ports.len());
    }

    fn write_port(dir: &Path, folder: &str, json: &str) {
        std::fs::create_dir_all(dir.join(folder)).unwrap();
        std::fs::write(dir.join(folder).join("port.json"), json).unwrap();
    }

    #[test]
    fn art_is_found_through_the_port_json_not_the_launchers_name() {
        let dir = TestDir::new("art");
        // "Animal Kart.sh" starts animalkart/: the folder is not named like the script.
        write_port(
            &dir,
            "animalkart",
            r#"{"name":"animalkart.zip","items":["Animal Kart.sh","animalkart"],"attr":{"title":"Animal Kart","image":{"screenshot":"screenshot.jpg","covers":["cover.png"]}},"status":{"md5":"aaa"}}"#,
        );
        write_port(&dir, "old", r#"{"name":"old.zip","items":["Old.sh","old"],"attr":{"title":"Old"}}"#);
        let index = scan_installed(&dir);
        let kart = &index["Animal Kart.sh"];
        assert_eq!(kart.name, "animalkart.zip");
        assert_eq!(kart.md5.as_deref(), Some("aaa"));
        assert_eq!(kart.images[0], dir.join("animalkart/cover.png"), "the cover first: it is the box");
        assert_eq!(kart.images[1], dir.join("animalkart/screenshot.jpg"), "then the screenshot");
        assert!(kart.images.contains(&PathBuf::from(PM_DIR).join("config/images_pm/animalkart.screenshot.jpg")), "PortMaster's cached copy last");
        // A port.json without the image part or the status still gives a fallback list and no version.
        let old = &index["Old.sh"];
        assert_eq!(old.md5, None);
        assert!(old.images.contains(&dir.join("old/screenshot.png")));
        // Not a port: PortMaster itself, and a folder without port.json.
        write_port(&dir, "PortMaster", r#"{"items":["Nope.sh"],"attr":{}}"#);
        std::fs::create_dir_all(dir.join("plain")).unwrap();
        assert!(!scan_installed(&dir).contains_key("Nope.sh"));
    }

    #[test]
    fn an_update_needs_both_versions_and_a_difference() {
        assert!(newer(Some("aaa"), Some("bbb")));
        assert!(!newer(Some("aaa"), Some("aaa")), "same version");
        assert!(!newer(None, Some("bbb")), "installed version unknown: quiet");
        assert!(!newer(Some("aaa"), None), "catalogue not read yet: quiet");
        assert!(!newer(Some(""), Some("bbb")));
        assert!(!newer(Some("aaa"), Some("")));
    }

    #[test]
    fn the_catalogue_carries_each_ports_version() {
        let json = br#"{"ports":{"2048.zip":{"name":"2048.zip","items":["2048.sh","2048/"],"attr":{"title":"2048","rtr":true,"arch":["aarch64"]},"source":{"size":1,"md5":"b41f"}},
            "nover.zip":{"name":"nover.zip","items":["N.sh","n"],"attr":{"title":"N","rtr":true,"arch":["aarch64"]},"source":{"size":1}}}}"#;
        let ports = parse_catalog(json);
        assert_eq!(ports.iter().find(|p| p.name == "2048.zip").unwrap().md5, "b41f");
        assert_eq!(ports.iter().find(|p| p.name == "nover.zip").unwrap().md5, "", "a catalogue entry without one never reads as an update");
        note_versions(&ports);
        let versions = VERSIONS.lock().unwrap();
        assert_eq!(versions.as_ref().unwrap().get("2048.zip").map(String::as_str), Some("b41f"));
        assert!(!versions.as_ref().unwrap().contains_key("nover.zip"));
        drop(versions);
        // A port listed only for removal announces no update on the shelf's card either.
        let mut kept = ports.clone();
        kept.iter_mut().filter(|p| p.name == "2048.zip").for_each(|p| p.remove_only = true);
        note_versions(&kept);
        assert!(!VERSIONS.lock().unwrap().as_ref().unwrap().contains_key("2048.zip"));
    }

    #[test]
    fn finds_an_installed_port_by_its_launcher() {
        let dir = TestDir::new("installed");
        for d in ["sprout", "PortMaster", "2048", "empty"] {
            std::fs::create_dir_all(dir.join(d)).unwrap();
        }
        // As harbourmaster writes it: the catalog entry plus "files" and "status".
        std::fs::write(
            dir.join("sprout/port.json"),
            r#"{"version":4,"name":"sprout.zip","items":["SPROUT.sh","sprout"],"items_opt":null,"attr":{"title":"-SPROUT-","inst":"Place the game files in sprout/assets.","rtr":false,"exp":false,"arch":["aarch64"]},"status":{"status":"Installed"},"files":{"port.json":"sprout/port.json","SPROUT.sh":"SPROUT.sh","sprout":"sprout"}}"#,
        )
        .unwrap();
        std::fs::write(dir.join("2048/port.json"), r#"{"items":["2048.sh","2048/"],"attr":{"title":"2048","rtr":true}}"#).unwrap();
        std::fs::write(dir.join("PortMaster/port.json"), r#"{"items":["SPROUT.sh"],"attr":{"title":"not a port"}}"#).unwrap();
        let p = installed_port(&dir, &dir.join("SPROUT.sh")).unwrap();
        assert_eq!((p.title.as_str(), p.dir.as_str(), p.rtr), ("-SPROUT-", "sprout", false));
        assert_eq!(p.instructions, "Place the game files in sprout/assets.");
        assert!(p.written.is_some());
        assert!(installed_port(&dir, &dir.join("2048.sh")).unwrap().rtr);
        assert_eq!(installed_port(&dir, &dir.join("Other.sh")), None);
        // A hand-made port.json without "rtr" is never treated as needing files.
        std::fs::write(dir.join("empty/port.json"), r#"{"items":["Empty.sh","empty"],"attr":{"title":"Empty"}}"#).unwrap();
        assert!(installed_port(&dir, &dir.join("Empty.sh")).unwrap().rtr);
    }

    #[test]
    fn baseos_h700_capabilities_cover_all_models_armhf_vulkan_and_glibc_235() {
        let board = |key: &str| crate::device::Model::H700(crate::device::H700_BOARDS.iter().find(|b| b.key == key).unwrap());
        let v = baseos_capabilities_for(Some(board("rg40xx-v")));
        assert!(v.contains(&"aarch64") && v.contains(&"armhf") && v.contains(&"vulkan") && v.contains(&"analog_1") && !v.contains(&"analog_2") && !v.contains(&"opengl"), "{v:?}");
        let sp = baseos_capabilities_for(Some(board("rg35xx-sp")));
        assert!(sp.contains(&"640x480") && sp.contains(&"4:3") && sp.contains(&"lowres") && !sp.contains(&"analog_1"), "{sp:?}");
        let h = baseos_capabilities_for(Some(board("rg35xx-h")));
        assert!(h.contains(&"analog_1") && h.contains(&"analog_2"), "{h:?}");
        let cube = baseos_capabilities_for(Some(board("rgcubexx")));
        assert!(cube.contains(&"720x720") && cube.contains(&"1:1") && cube.contains(&"hires") && cube.contains(&"analog_2"), "{cube:?}");
        let gba = baseos_capabilities_for(Some(board("rg34xx")));
        assert!(gba.contains(&"720x480") && gba.contains(&"3:2") && gba.contains(&"lowres") && !gba.contains(&"analog_1"), "{gba:?}");

        let json = br#"{"ports":{
            "arm32.zip":{"name":"arm32.zip","items":["Arm32.sh","arm32"],"attr":{"title":"Arm32","arch":["armhf"],"reqs":[],"min_glibc":"2.35"},"source":{}},
            "vulk.zip":{"name":"vulk.zip","items":["Vulk.sh","vulk"],"attr":{"title":"Vulk","arch":["aarch64"],"reqs":["vulkan"],"min_glibc":"2.35"},"source":{}},
            "toonew.zip":{"name":"toonew.zip","items":["TooNew.sh","toonew"],"attr":{"title":"TooNew","arch":["aarch64"],"reqs":[],"min_glibc":"2.36"},"source":{}},
            "deskgl.zip":{"name":"deskgl.zip","items":["DeskGL.sh","deskgl"],"attr":{"title":"DeskGL","arch":["aarch64"],"reqs":["opengl"]},"source":{}},
            "weston.zip":{"name":"weston.zip","items":["Weston.sh","weston"],"attr":{"title":"Weston","arch":["aarch64"],"runtime":["weston_pkg_0.2"]},"source":{}},
            "ra.zip":{"name":"2048.zip","items":["2048.sh","2048"],"attr":{"title":"2048","arch":["aarch64"]},"source":{}}
        }}"#;
        let offered = parse_catalog_for_glibc(json, Some(&h), (2, 35));
        assert_eq!(offered.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(), ["arm32.zip", "vulk.zip"],
            "BaseOS accepts aarch64 + armhf + vulkan up to GLIBC 2.35 and rejects 2.36, desktop OpenGL, Weston, and RetroArch");
        let brick = parse_catalog_for_glibc(json, Some(&["aarch64", "analog_0"]), (2, 33));
        assert!(brick.is_empty(), "TrimUI Brick must keep its 2.33 / aarch64 / no-vulkan filter: {brick:?}");
    }

    #[test]
    fn baseos_portmaster_asound_uses_direct_plug_without_dmix() {
        let cfg = alsa_uncommented(include_str!("../deploy/baseos/portmaster/asound.conf"));
        assert!(!cfg.contains("dmix"), "BaseOS kernel has no SYSVIPC so PortMaster asound.conf must never use dmix: {cfg}");
        assert!(alsa_mixer(&cfg, "!default").is_none(), "no dmix chain on BaseOS");
        let default = alsa_pcm(&cfg, "!default").expect("BaseOS PortMaster asound.conf defines pcm.!default");
        assert!(default.contains("type asym") && default.contains("playback.pcm") && default.contains("capture.pcm"), "{default}");
        let playback = alsa_slave(default).expect("playback.pcm");
        let block = alsa_pcm(&cfg, playback).expect("playback block");
        assert!(block.contains("type plug"), "{block}");
        let codec_name = alsa_slave(block).expect("plug slave");
        let codec = alsa_pcm(&cfg, codec_name).expect("codec hw block");
        assert!(codec.contains("type hw") && codec.contains("card audiocodec") && codec.contains("device 0"), "{codec}");
    }
}
