//! RomM on the mini: battery saves kept in step with your RomM server, and single games from it onto the card. Small
//! on purpose: only while Wi-Fi is up and a server is set up, one thread at the lowest priority, never while a game runs.
//!
//! * **The server.** `<data>/romm.json` on the card, written on a computer: `{"server": "http://192.168.1.20:8080",
//!   "token": "..."}` (a RomM API token), or `"user"` and `"password"` for HTTP Basic sign-in. A pairing the big
//!   pocket-ui made (`<data>/romm/account.json` with its `token`) works as well. The token and the password are never
//!   logged, never on a command line, never shown.
//! * **The list.** RomM's platforms, then the games of the platforms this card has a folder for, 50 at a time, kept
//!   small: id, file, name, size and RomM's MD5 (no descriptions, no pictures). Games of several files stay on the server.
//! * **Saves.** The big pocket-ui's own sync (`pocket_ui::romm_saves::sync_game_report`): RomM's `autosave` slot, the version
//!   both sides last agreed on per game (`<data>/romm/save-sync.json`), a save that changed on one side goes to the
//!   other, played apart on both sides: the newer wins and the other is kept. A game counts as RomM's only when its file
//!   is RomM's (size and MD5, checked once: `romm_saves::is_romms_file`). Before a save here is replaced it is copied to
//!   `<save>.romm-local.bak` (written whole, then renamed); RomM's version that ours replaced there is kept as `<save>.romm.bak`.
//!   Only private battery saves without a separate clock participate.
//! * **Never while a game runs.** This process becomes the game when one starts (exec): the shell closes the sync's
//!   gate first (`Gate::close` waits for a write under way), so no save is written after that.
//! * **A game from RomM.** The big pocket-ui's download (`pocket_ui::romm::download`): the free space checked first, the
//!   file streamed into `Roms/<SYSTEM>/.pocket-ui-romm/<id>/<file>.part`, its size checked, one rename into
//!   `Roms/<SYSTEM>/` that never replaces a file. Wi-Fi gone or B: the download stops, the part stays and the next try
//!   goes on from there; a half file is never in the games' folder.
//! * **Zero network** with Wi-Fi off, on the Mini v4, or without `romm.json`: nothing is started, asked or written.

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use pocket_ui::romm::{Failure, Fetched};
use pocket_ui::romm_net::{Answer, Net};
use pocket_ui::romm_saves::{self as saves, Gate, Outcome, Place};

/// The configuration file on the card (`<data>/romm.json`).
pub const CONFIG_FILE: &str = "romm.json";
/// Games asked for per page of the list (RomM's game entries are a few KB each).
const PAGE: usize = 50;
/// The largest answer kept in memory: one page of the list.
const MAX_ANSWER: u64 = 4 << 20;
/// The most games the list keeps (more are counted, not listed).
const MAX_GAMES: usize = 20_000;

/// How the mini signs in. Never printed (`Debug` shows only which kind).
#[derive(Clone, PartialEq, Eq)]
pub enum Auth {
    Token(String),
    /// `user:password` in Base64.
    Basic(String),
}

impl std::fmt::Debug for Auth {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Auth::Token(_) => "Token(..)",
            Auth::Basic(_) => "Basic(..)",
        })
    }
}

impl Auth {
    fn header(&self) -> String {
        match self {
            Auth::Token(t) => format!("Bearer {t}"),
            Auth::Basic(b) => format!("Basic {b}"),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Config {
    /// The server's origin (`pocket_ui::romm::normalize_server`).
    pub server: String,
    pub auth: Auth,
    /// RomM's id of this device, from the big pocket-ui's pairing: uploads name it, so RomM refuses one over a save not
    /// seen here. `romm.json` has none.
    pub device_id: Option<String>,
}

/// Base64 (RFC 4648, with padding) for the Basic sign-in.
fn base64(b: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(b.len().div_ceil(3) * 4);
    for c in b.chunks(3) {
        let n = (u32::from(c[0]) << 16) | (u32::from(*c.get(1).unwrap_or(&0)) << 8) | u32::from(*c.get(2).unwrap_or(&0));
        for i in 0..4 {
            if i <= c.len() {
                out.push(A[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

/// A value that can go into a header: printable, no line breaks.
fn plain(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| !c.is_control())
}

/// The server as `romm.json` says (or the big pocket-ui's pairing); None: RomM is not set up, nothing goes online.
pub fn config(data_dir: &Path) -> Option<Config> {
    if let Ok(text) = std::fs::read_to_string(data_dir.join(CONFIG_FILE)) {
        let v: serde_json::Value = serde_json::from_str(&text).ok()?;
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::trim).unwrap_or_default().to_string();
        let server = pocket_ui::romm::normalize_server(&if s("server").is_empty() { s("url") } else { s("server") }).ok()?;
        let (token, user) = (s("token"), s("user"));
        let password = v.get("password").and_then(|x| x.as_str()).unwrap_or_default().to_string();
        let auth = if !token.is_empty() {
            token.chars().all(|c| c.is_ascii_graphic()).then(|| Auth::Token(token))?
        } else if plain(&user) && plain(&password) && !user.contains(':') {
            Auth::Basic(base64(format!("{user}:{password}").as_bytes()))
        } else {
            return None;
        };
        return Some(Config { server, auth, device_id: None });
    }
    let a = pocket_ui::romm::account(data_dir)?;
    Some(Config { server: a.server, auth: Auth::Token(pocket_ui::romm::token(data_dir)?), device_id: a.device_id })
}

// ---- the way to the server ----------------------------------------------------------------------------------------

/// RomM over HTTP or HTTPS (ureq with rustls, as `scraper::Https`), signed in with the configuration's own header: the
/// token the shared code hands in is not used (it is the same one, or a Basic sign-in instead).
pub struct Https {
    agent: ureq::Agent,
    auth: String,
}

/// Why no answer came, as the big pocket-ui's ways to the server say it (`pocket_ui::romm_net`). rustls' error lies
/// inside ureq's and is known by its text: rustls is no dependency of the mini's own.
fn why(e: &ureq::Transport) -> Failure {
    if e.kind() == ureq::ErrorKind::Dns {
        return pocket_ui::romm_net::name_not_found(pocket_ui::romm_net::has_route());
    }
    if e.to_string().contains("invalid peer certificate") { Failure::Untrusted } else { Failure::Unreachable }
}

impl Https {
    pub fn new(cfg: &Config) -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(std::time::Duration::from_secs(8))
            .timeout_read(std::time::Duration::from_secs(30))
            .user_agent(concat!("pocket-ui-mini/", env!("CARGO_PKG_VERSION")))
            .build();
        Https { agent, auth: cfg.auth.header() }
    }

    fn answer(sent: Result<ureq::Response, ureq::Error>) -> Answer {
        let resp = match sent {
            Ok(r) => r,
            Err(ureq::Error::Status(_, r)) => r,
            // The address may carry ids: never logged, only that there was no answer.
            Err(ureq::Error::Transport(e)) => return Answer::without(why(&e)),
        };
        let status = resp.status();
        let mut body = Vec::new();
        match resp.into_reader().take(MAX_ANSWER + 1).read_to_end(&mut body) {
            Ok(_) if body.len() as u64 <= MAX_ANSWER => Answer { status, body },
            _ => Answer::none(),
        }
    }
}

impl Net for Https {
    fn call(&self, method: &str, url: &str, _token: Option<&str>, json: Option<&str>) -> Answer {
        let req = self.agent.request(method, url).set("Authorization", &self.auth);
        Self::answer(match json {
            Some(j) => req.set("Content-Type", "application/json").send_string(j),
            None => req.call(),
        })
    }

    fn fetch(&self, url: &str, _token: &str, part: &Path, size: u64, stop: &AtomicBool, progress: &(dyn Fn(u64) + Sync)) -> Fetched {
        let have = std::fs::metadata(part).map_or(0, |m| m.len());
        let mut req = self.agent.get(url).set("Authorization", &self.auth);
        if have > 0 {
            req = req.set("Range", &format!("bytes={have}-"));
        }
        let resp = match req.call() {
            Ok(r) => r,
            Err(ureq::Error::Status(code, _)) => return Fetched::Status(code),
            Err(ureq::Error::Transport(e)) => return Fetched::without(why(&e)),
        };
        let status = resp.status();
        if status != 200 && status != 206 {
            return Fetched::Status(status);
        }
        // A server that ignored the range sends the whole file: the part starts again.
        let opened = if status == 206 { std::fs::OpenOptions::new().append(true).open(part) } else { std::fs::File::create(part) };
        let Ok(mut file) = opened else { return Fetched::CantWrite };
        let mut len = if status == 206 { have } else { 0 };
        let mut r = resp.into_reader();
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            if stop.load(Relaxed) {
                let _ = file.sync_all();
                return Fetched::Stopped;
            }
            let n = match r.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(_) => {
                    let _ = file.sync_all();
                    return Fetched::Broke;
                }
            };
            if let Err(e) = file.write_all(&buf[..n]) {
                return if e.raw_os_error() == Some(libc::ENOSPC) { Fetched::NoSpace } else { Fetched::CantWrite };
            }
            len += n as u64;
            if size > 0 && len > size {
                return Fetched::Broke;
            }
            progress(len);
        }
        if file.sync_all().is_err() {
            return Fetched::CantWrite;
        }
        Fetched::Done
    }

    fn upload(&self, url: &str, _token: &str, field: &str, name: &str, file: &Path) -> Answer {
        let Ok(bytes) = std::fs::read(file) else { return Answer::none() };
        let (kind, body) = pocket_ui::romm_net::multipart(field, name, &bytes);
        Self::answer(self.agent.post(url).set("Authorization", &self.auth).set("Content-Type", &kind).send_bytes(&body))
    }
}

// ---- the list -----------------------------------------------------------------------------------------------------

/// RomM's names of the platforms for each of the mini's systems (`library::SYSTEMS`), as `slug` or `fs_slug`.
pub fn slugs(system: &str) -> &'static [&'static str] {
    match system {
        "gb" => &["gb"],
        "gbc" => &["gbc"],
        "gba" => &["gba"],
        "nes" => &["nes", "famicom", "fds"],
        "snes" => &["snes", "sfam"],
        "megadrive" => &["genesis", "genesis-slash-megadrive", "megadrive", "md"],
        "mastersystem" => &["sms", "master-system", "mastersystem"],
        "gamegear" => &["gamegear", "game-gear", "gg"],
        "pcengine" => &["tg16", "pce", "pc-engine", "turbografx16--1", "turbografx-16-slash-pc-engine"],
        "ngp" => &["ngp", "ngpc", "neo-geo-pocket", "neo-geo-pocket-color"],
        "wonderswan" => &["wonderswan", "wonderswan-color", "ws", "wsc"],
        "atari2600" => &["atari2600", "atari-2600"],
        "atarilynx" => &["lynx", "atari-lynx", "atarilynx"],
        "virtualboy" => &["virtualboy", "virtual-boy", "vb"],
        "pokemini" => &["pokemon-mini", "pokemini"],
        "segacd" => &["segacd", "sega-cd"],
        "psx" => &["psx", "ps", "ps1"],
        "pico8" => &["pico-8", "pico8", "pico"],
        "arcade" => &["arcade", "mame", "fbneo"],
        "neogeo" => &["neogeoaes", "neogeomvs", "neo-geo", "neogeo"],
        _ => &[],
    }
}

/// The mini's system for a RomM platform.
pub fn system_of_platform(slug: &str, fs_slug: &str) -> Option<&'static str> {
    crate::library::SYSTEMS.iter().map(|(_, id, _)| *id).find(|id| slugs(id).iter().any(|s| s.eq_ignore_ascii_case(slug) || s.eq_ignore_ascii_case(fs_slug)))
}

/// One game on the server the card can take: a single file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Remote {
    pub id: u64,
    /// The mini's system id ("gba").
    pub system: String,
    pub file: String,
    pub name: String,
    pub size: u64,
    pub md5: Option<String>,
}

#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct List {
    pub games: Vec<Remote>,
    /// Games left on the server: several files, a platform the card has no folder for, a file the system doesn't take.
    pub skipped: usize,
}

#[derive(serde::Deserialize)]
struct PlatformJson {
    id: u64,
    #[serde(default)]
    slug: String,
    #[serde(default)]
    fs_slug: String,
    #[serde(default)]
    rom_count: u64,
}

#[derive(serde::Deserialize)]
struct PageJson {
    #[serde(default)]
    items: Vec<RomJson>,
    #[serde(default)]
    total: Option<u64>,
}

#[derive(serde::Deserialize)]
struct RomJson {
    id: u64,
    #[serde(default)]
    fs_name: String,
    #[serde(default)]
    name: Option<String>,
    #[serde(default)]
    fs_size_bytes: u64,
    #[serde(default)]
    has_multiple_files: bool,
    #[serde(default)]
    missing_from_fs: bool,
    #[serde(default)]
    files: Vec<FileJson>,
}

#[derive(serde::Deserialize)]
struct FileJson {
    #[serde(default)]
    file_name: String,
    #[serde(default)]
    md5_hash: Option<String>,
}

/// A file name that is safe to make on the card.
fn plain_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 255 && !n.starts_with('.') && !n.contains(['/', '\\', '\0', ':', '*', '?', '"', '<', '>', '|']) && n.trim() == n
}

fn status_failure(a: &Answer) -> Option<Failure> {
    a.failure()
}

/// Reads the server's games of the systems in `systems` (the mini's ids the card has a folder for). `stop`: given up
/// between two pages.
pub fn fetch_list(net: &dyn Net, server: &str, systems: &[&str], stop: &dyn Fn() -> bool) -> Result<List, Failure> {
    let a = net.call("GET", &format!("{server}/api/platforms"), None, None);
    if let Some(f) = status_failure(&a) {
        return Err(f);
    }
    let platforms: Vec<PlatformJson> = serde_json::from_slice(&a.body).map_err(|_| Failure::NotRomm)?;
    drop(a);
    let mut list = List::default();
    for p in platforms.iter().filter(|p| p.rom_count > 0) {
        let Some(sys) = system_of_platform(&p.slug, &p.fs_slug).filter(|s| systems.contains(s)) else {
            list.skipped += p.rom_count as usize;
            continue;
        };
        let exts = crate::library::SYSTEMS.iter().find(|(_, id, _)| *id == sys).map_or(&[][..], |(_, _, e)| *e);
        let mut offset = 0usize;
        loop {
            if stop() {
                return Err(Failure::Stopped);
            }
            let url = format!("{server}/api/roms?platform_ids={}&limit={PAGE}&offset={offset}&order_by=name&order_dir=asc&with_files=true&with_char_index=false&with_filter_values=false", p.id);
            let a = net.call("GET", &url, None, None);
            if let Some(f) = status_failure(&a) {
                return Err(f);
            }
            let page: PageJson = serde_json::from_slice(&a.body).map_err(|_| Failure::NotRomm)?;
            drop(a);
            let n = page.items.len();
            for r in page.items {
                let ext = r.fs_name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
                if r.has_multiple_files || r.missing_from_fs || !plain_name(&r.fs_name) || !exts.contains(&ext.as_str()) || list.games.len() >= MAX_GAMES {
                    list.skipped += 1;
                    continue;
                }
                let md5 = r.files.iter().find(|f| f.file_name == r.fs_name).or(r.files.first()).and_then(|f| f.md5_hash.clone()).filter(|h| h.len() == 32 && h.bytes().all(|b| b.is_ascii_hexdigit())).map(|h| h.to_ascii_lowercase());
                let stem = r.fs_name.rsplit_once('.').map_or(r.fs_name.as_str(), |(s, _)| s).to_string();
                let name = r.name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| pocket_ui::disc_serial::shelf_name(&stem));
                list.games.push(Remote { id: r.id, system: sys.to_string(), file: r.fs_name, name, size: r.fs_size_bytes, md5 });
            }
            offset += n;
            if n == 0 || n < PAGE || page.total.is_some_and(|t| offset as u64 >= t) {
                break;
            }
        }
    }
    // The same file twice in one system (two platforms that are one system here): the first is kept.
    let mut seen = std::collections::HashSet::new();
    let before = list.games.len();
    list.games.retain(|g| seen.insert((g.system.clone(), g.file.to_lowercase())));
    list.skipped += before - list.games.len();
    list.games.sort_by_cached_key(|g| (g.system.clone(), g.name.to_lowercase()));
    Ok(list)
}

/// The card's folder for a system id: the folder its games are in, else the first `Roms/<FOLDER>` whose name is the
/// system's (Allium makes them all, empty).
pub fn folder_for(roms: &Path, system: &str, local: &[pocket_ui::library::System]) -> Option<PathBuf> {
    if let Some(s) = local.iter().find(|s| s.name == system) {
        if let Some(dir) = s.games.iter().filter_map(|g| g.path.parent()).find(|p| p.parent() == Some(roms)) {
            return Some(dir.to_path_buf());
        }
    }
    let mut dirs: Vec<PathBuf> = std::fs::read_dir(roms).ok()?.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).map(|e| e.path()).collect();
    dirs.sort();
    dirs.into_iter().find(|d| d.file_name().and_then(|n| n.to_str()).and_then(crate::library::system_of_folder).is_some_and(|(id, _)| id == system))
}

/// The card's systems with a folder (the ones the list is read for).
pub fn card_systems(roms: &Path) -> Vec<&'static str> {
    let mut v: Vec<&'static str> = std::fs::read_dir(roms)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| e.file_type().is_ok_and(|t| t.is_dir()))
        .filter_map(|e| crate::library::system_of_folder(e.file_name().to_str()?).map(|(id, _)| id))
        .collect();
    v.sort_unstable();
    v.dedup();
    v
}

/// The server's games that are not on the card (by system and file name).
pub fn missing(list: &List, local: &[pocket_ui::library::System]) -> Vec<Remote> {
    let have: std::collections::HashSet<(String, String)> =
        local.iter().flat_map(|s| s.games.iter().filter_map(move |g| Some((s.name.clone(), g.path.file_name()?.to_str()?.to_lowercase())))).collect();
    list.games.iter().filter(|g| !have.contains(&(g.system.clone(), g.file.to_lowercase()))).cloned().collect()
}

/// The card's games that are on the server too, by system and file name: (RomM's game, the file here).
pub fn matched<'a>(list: &'a List, local: &[pocket_ui::library::System]) -> Vec<(&'a Remote, PathBuf)> {
    let by: HashMap<(&str, String), &Remote> = list.games.iter().map(|g| ((g.system.as_str(), g.file.to_lowercase()), g)).collect();
    let mut v = Vec::new();
    for s in local {
        for g in &s.games {
            let Some(file) = g.path.file_name().and_then(|n| n.to_str()) else { continue };
            if let Some(r) = by.get(&(s.name.as_str(), file.to_lowercase())) {
                v.push((*r, g.path.clone()));
            }
        }
    }
    v
}

// ---- saves --------------------------------------------------------------------------------------------------------

fn file_time(m: &std::fs::Metadata) -> u64 {
    m.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map_or(0, |d| d.as_secs())
}

/// A save in Allium's folders, as the shared sync wants it (`romm_saves::Place`): replaced only after a copy of it went
/// to `<save>.romm-local.bak`, both written whole and renamed into place.
pub struct MiniPlace {
    pub save: PathBuf,
    /// `<saves root>/states`: the game's Continue state there (`<game>.state.auto`) is newer play than a save.
    pub states: PathBuf,
}

impl MiniPlace {
    pub fn bak(&self) -> PathBuf {
        let mut s = self.save.clone().into_os_string();
        s.push(".romm-local.bak");
        PathBuf::from(s)
    }

    pub fn romm_bak(&self) -> PathBuf {
        let mut s = self.save.clone().into_os_string();
        s.push(".romm.bak");
        PathBuf::from(s)
    }

    fn stem(&self) -> String {
        self.save.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_string()
    }
}

impl Place for MiniPlace {
    fn read(&self) -> std::io::Result<Option<(Vec<u8>, u64)>> {
        match std::fs::symlink_metadata(&self.save) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(e),
            Ok(m) if !m.is_file() => Err(std::io::Error::other("the save is not a plain file")),
            Ok(m) if m.len() > saves::MAX_SAVE => Err(std::io::Error::other("the save is too big to be a battery save")),
            Ok(m) => Ok(Some((std::fs::read(&self.save)?, file_time(&m)))),
        }
    }

    fn install(&self, bytes: &[u8], at: u64, still: &dyn Fn() -> Result<(), String>) -> Result<(), String> {
        still()?;
        if let Some((old, _)) = self.read().map_err(|e| e.to_string())? {
            crate::core::saves::write_atomic(&self.bak(), &old).map_err(|e| format!("the backup {}: {e}", self.bak().display()))?;
        }
        if let Some(d) = self.save.parent() {
            std::fs::create_dir_all(d).map_err(|e| e.to_string())?;
        }
        still()?;
        if !crate::core::saves::vacant(&self.save.with_extension("rtc")) { return Err("Clock file needs paired sync".into()); }
        crate::core::saves::write_atomic(&self.save, bytes).map_err(|e| e.to_string())?;
        if at >= saves::CLOCK_SET {
            if let Ok(f) = std::fs::File::options().write(true).open(&self.save) {
                let _ = f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(at));
            }
        }
        Ok(())
    }

    fn keep(&self, bytes: &[u8]) -> Result<(), String> {
        crate::core::saves::write_atomic(&self.romm_bak(), bytes).map_err(|e| e.to_string())
    }

    fn name(&self) -> String {
        self.save.file_name().and_then(|n| n.to_str()).unwrap_or("save.srm").to_string()
    }

    fn keeps_history(&self) -> bool {
        false
    }

    fn continue_time(&self) -> Option<u64> {
        let want = format!("{}.state.auto", self.stem());
        std::fs::metadata(self.states.join(want)).ok().map(|m| file_time(&m))
    }
}

// A shelf start may wait for a local read or rename, never a request.
// Acquire this before player.lock and release the file descriptor first.
static CARD_IO: Mutex<()> = Mutex::new(());
type LocalGuard = (crate::core::saves::FlockGuard, std::sync::MutexGuard<'static, ()>);

fn local_guard(sd: &Path, data: &Path, wanted: &dyn Fn() -> bool) -> Result<LocalGuard, String> {
    let guard = CARD_IO.lock().unwrap_or_else(|e| e.into_inner());
    if !wanted() { return Err("Sync stopped".into()); }
    Ok((crate::savecare::ready(sd, data)?, guard))
}

/// Keep the cross-process player lock strictly around card operations. The
/// sync engine calls read again inside install, and the save's time belongs to
/// the same locked write.
struct CardPlace<'a> {
    local: MiniPlace,
    sd: &'a Path,
    data: &'a Path,
    rom: &'a Path,
    system: &'a str,
    resolver: &'a crate::core::resolver::Resolver,
    wanted: &'a dyn Fn() -> bool,
    installing: std::cell::RefCell<Option<LocalGuard>>,
}

impl CardPlace<'_> {
    fn acquire(&self) -> Result<LocalGuard, String> {
        let lock = local_guard(self.sd, self.data, self.wanted)?;
        // Re-read the selected library and profile, retaining the batch's
        // collision index instead of walking the entire card for each file.
        let paths = self.resolver.selected(self.system, self.rom)?;
        if paths.srm() != self.local.save || !crate::core::saves::vacant(&paths.rtc()) {
            return Err("Save profile or clock changed".into());
        }
        Ok(lock)
    }
}

impl Place for CardPlace<'_> {
    fn read(&self) -> std::io::Result<Option<(Vec<u8>, u64)>> {
        let _lock = if self.installing.borrow().is_none() {
            Some(self.acquire().map_err(std::io::Error::other)?)
        } else { None };
        self.local.read()
    }

    fn install(&self, bytes: &[u8], at: u64, still: &dyn Fn() -> Result<(), String>) -> Result<(), String> {
        self.installing.replace(Some(self.acquire()?));
        let result = self.local.install(bytes, at, still);
        self.installing.take();
        result
    }

    fn keep(&self, bytes: &[u8]) -> Result<(), String> {
        let _lock = self.acquire()?;
        self.local.keep(bytes)
    }

    fn name(&self) -> String { self.local.name() }
    fn keeps_history(&self) -> bool { false }
    fn continue_time(&self) -> Option<u64> {
        let _lock = self.acquire().ok()?;
        self.local.continue_time()
    }
}

/// What the sync of the card's saves did.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Synced {
    pub sent: usize,
    pub fetched: usize,
    /// Played apart: the newer won, the other is kept.
    pub kept: usize,
    pub same: usize,
    /// Not now (no answer, a game starting): they go next time.
    pub waiting: usize,
    pub failed: usize,
    /// On the server under the same name, but another file (another dump): left alone.
    pub other_file: usize,
    /// RomM holds other saves of the game than its default slot's (another slot or channel, or a newer save from
    /// another emulator, `romm_saves::UnsyncedSaves`): never taken on their own, and never "in step" either.
    pub elsewhere: usize,
    /// Games this run found waiting for a choice (`romm_saves::TWO_SAVES`), by RomM's name. The mini has no page to
    /// choose on, so nothing of them syncs: the RomM page names them ([`waiting_choices`]).
    pub choose: Vec<String>,
}

/// Syncs the battery save of every card game that is RomM's (see the module). `wanted` is asked before each game.
pub fn sync_saves(
    net: &dyn Net,
    cfg: &Config,
    data_dir: &Path,
    saves_root: &Path,
    games: &[(&Remote, PathBuf)],
    gate: &Gate,
    wanted: &dyn Fn() -> bool,
) -> Synced {
    let Some(sd) = saves_root.parent().and_then(Path::parent) else {
        return Synced { failed: games.len(), ..Synced::default() };
    };
    if local_guard(sd, data_dir, wanted).is_err() {
        return Synced { waiting: games.len(), ..Synced::default() };
    }
    let Ok(resolver) = crate::core::resolver::Resolver::new(sd, data_dir) else {
        return Synced { failed: games.len(), ..Synced::default() };
    };
    let mut out = Synced::default();
    for (r, rom) in games {
        if !wanted() {
            break;
        }
        let Ok(paths) = resolver.selected(&r.system, rom) else {
            // An unplayed card without a profile has no save to sync.
            if saves_root.exists() || data_dir.join("games-v2").exists() {
                out.failed += 1;
            }
            continue;
        };
        let save = paths.srm();
        if crate::core::saves::vacant(&save) {
            continue;
        }
        if !crate::core::saves::vacant(&paths.rtc()) {
            out.waiting += 1;
            continue;
        }
        let files = [saves::GameFile {
            path: rom.clone(),
            size: Some(r.size).filter(|s| *s > 0),
            md5: r.md5.clone(),
        }];
        // RomM's MD5 of a zipped game may be the one of the game inside: the entry the launch takes, by the system's own
        // extensions (`romm_saves::is_romms_file` streams only that entry).
        if !saves::is_romms_file(data_dir, r.id, &files, &game_exts(&r.system)) {
            out.other_file += 1;
            continue;
        }
        let place = CardPlace {
            local: MiniPlace { save, states: paths.states },
            sd, data: data_dir, rom, system: &r.system, resolver: &resolver, wanted, installing: Default::default(),
        };
        let ctx = saves::Ctx {
            net,
            server: &cfg.server,
            token: "",
            device_id: cfg.device_id.as_deref(),
            data_dir,
            emulator: "pocket-ui-mini",
            wanted,
            gate,
        };
        let report = saves::sync_game_report(&ctx, r.id, None, &place);
        if report.unsynced != saves::UnsyncedSaves::None {
            out.elsewhere += 1;
        }
        match report.outcome {
            Outcome::Same if report.unsynced != saves::UnsyncedSaves::None => {}
            Outcome::Same => out.same += 1,
            Outcome::Sent => out.sent += 1,
            Outcome::Fetched { .. } => out.fetched += 1,
            Outcome::KeptOurs | Outcome::KeptTheirs { .. } | Outcome::KeptAside => out.kept += 1,
            Outcome::Waiting(_) | Outcome::NotFetched(_) | Outcome::Late => out.waiting += 1,
            Outcome::Failed(why) => {
                crate::log(&format!("romm: the save of {} not synced: {why}", r.file));
                if why == saves::TWO_SAVES {
                    remember_choice(data_dir, r.id, &r.name);
                    out.choose.push(r.name.clone());
                } else {
                    out.failed += 1;
                }
            }
        }
    }
    out
}

/// The names of the games whose saves wait for a choice: the shared book keeps a choice by RomM's game id alone.
pub const CHOICE_NAMES: &str = "romm-two-saves.json";

fn choice_names(data_dir: &Path) -> BTreeMap<u64, String> {
    std::fs::read(data_dir.join(CHOICE_NAMES)).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default()
}

fn keep_choice_names(data_dir: &Path, names: &BTreeMap<u64, String>) {
    let kept = serde_json::to_vec(names).map_err(|e| e.to_string()).and_then(|json| crate::core::saves::write_atomic(&data_dir.join(CHOICE_NAMES), &json).map_err(|e| e.to_string()));
    if let Err(e) = kept {
        crate::log(&format!("romm: {CHOICE_NAMES} not written: {e}"));
    }
}

fn remember_choice(data_dir: &Path, id: u64, name: &str) {
    let mut names = choice_names(data_dir);
    if names.insert(id, name.to_string()).as_deref() != Some(name) {
        keep_choice_names(data_dir, &names);
    }
}

/// The games whose save waits for a choice, by name (empty for one never named). Read from the book on the card, so it
/// holds without a run (after a start, with no Wi-Fi); names of settled choices are dropped.
pub fn waiting_choices(data_dir: &Path) -> Vec<String> {
    let waiting = saves::Book::load(data_dir).conflicts();
    let mut names = choice_names(data_dir);
    let kept = names.len();
    names.retain(|id, _| waiting.contains(id));
    if names.len() != kept {
        keep_choice_names(data_dir, &names);
    }
    waiting.iter().map(|id| names.get(id).cloned().unwrap_or_default()).collect()
}

/// The extensions of the game file a launch takes out of an archive for `system` (the folder's own list without the
/// archives themselves); empty for a system the mini does not list.
pub fn game_exts(system: &str) -> Vec<&'static str> {
    crate::library::system_of_folder(system)
        .map(|(_, exts)| exts.iter().copied().filter(|e| !matches!(*e, "zip" | "7z")).collect())
        .unwrap_or_default()
}

// ---- the worker ---------------------------------------------------------------------------------------------------

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// No `romm.json`: nothing goes online.
    NotSetUp,
    /// Set up; waits for Wi-Fi.
    NoWifi,
    Reading,
    Syncing { done: usize, total: usize },
    /// The list is read (and the saves synced when that is on).
    Ready { synced: Option<Synced> },
    Failed(Failure),
}

/// A game coming from RomM: its row and its progress.
pub struct Download {
    pub game: Remote,
    pub progress: Arc<pocket_ui::romm::Progress>,
    pub result: Arc<Mutex<Option<Result<PathBuf, Failure>>>>,
}

/// RomM as the shelf runs it.
pub struct Romm {
    pub config: Option<Config>,
    pub status: Arc<Mutex<Status>>,
    pub list: Arc<Mutex<Option<List>>>,
    /// [`waiting_choices`] as of the start and the last run.
    pub choose: Arc<Mutex<Vec<String>>>,
    fresh: Arc<AtomicBool>,
    busy: Arc<AtomicBool>,
    stop: Arc<AtomicBool>,
    /// Closed before a game starts (`romm_saves::Gate`): no save is written after that.
    pub gate: Arc<Gate>,
    /// Pocket Sync's gate (`pocket_sync::Gate`): every start passes here, so it closes with RomM's.
    pub pocket_gate: Arc<crate::pocket_sync::Gate>,
    /// Whether the save sync is on (Settings, the RomM page), asked under the sync's lock.
    pub saves_on: Arc<AtomicBool>,
    pub download: Option<Download>,
    /// The run after a start already happened (one per start of the app; the page reads again when asked).
    done_once: bool,
    pub runs: usize,
}

impl Default for Romm {
    fn default() -> Self {
        Romm {
            config: None,
            status: Arc::new(Mutex::new(Status::NotSetUp)),
            list: Default::default(),
            choose: Default::default(),
            fresh: Default::default(),
            busy: Default::default(),
            stop: Default::default(),
            gate: Default::default(),
            pocket_gate: Default::default(),
            saves_on: Arc::new(AtomicBool::new(true)),
            download: None,
            done_once: false,
            runs: 0,
        }
    }
}

impl Romm {
    pub fn load(data_dir: &Path) -> Romm {
        let config = config(data_dir);
        let r = Romm { status: Arc::new(Mutex::new(if config.is_some() { Status::NoWifi } else { Status::NotSetUp })), config, ..Romm::default() };
        if let Some(c) = &r.config {
            *r.choose.lock().unwrap() = waiting_choices(data_dir);
            crate::log(&format!("romm: server {} ({:?})", pocket_ui::romm::shown_server(&c.server), c.auth));
        }
        r
    }

    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
    }

    pub fn busy(&self) -> bool {
        self.busy.load(Relaxed)
    }

    /// True when `tick` has work to attempt (avoids cloning `systems` on every main-loop iteration).
    pub fn is_due(&self, on: bool) -> bool {
        on && self.config.is_some() && !self.busy() && !self.done_once
    }

    pub fn take_fresh(&self) -> bool {
        self.fresh.swap(false, Relaxed)
    }

    /// The games not on the card, for the page.
    pub fn missing(&self, local: &[pocket_ui::library::System]) -> Vec<Remote> {
        self.list.lock().unwrap().as_ref().map(|l| missing(l, local)).unwrap_or_default()
    }

    /// A game is about to start: no save is written after this (a sync under way finishes its write first), the run
    /// and a download stop (the part stays for the next try).
    pub fn before_game(&self) {
        self.stop.store(true, Relaxed);
        if let Some(d) = &self.download {
            d.progress.stop.store(true, Relaxed);
        }
        self.gate.close();
        self.pocket_gate.close();
        drop(CARD_IO.lock().unwrap_or_else(|e| e.into_inner()));
    }

    pub fn prepare_launch(&self, sd: &Path, data: &Path) -> Result<(), String> {
        self.before_game();
        let recovered = crate::savecare::recover(sd, data);
        // Retire this worker even if the launch is cancelled. Only a new
        // worker can obtain a fresh ticket with its stop flag clear.
        self.after_no_game();
        recovered.map(|_| ())
    }

    /// The game did not start after all: saves may be written again.
    pub fn after_no_game(&self) {
        self.gate.open();
        self.pocket_gate.open();
    }

    /// Read the list again (the RomM page asks): at the next tick.
    pub fn again(&mut self) {
        if !self.busy() {
            self.done_once = false;
        }
    }

    /// The save sync was switched. What the last run said was said under the other setting; on again, a new run, after
    /// the one that may still be going (which began under the earlier setting).
    pub fn set_saves(&mut self, on: bool) {
        self.saves_on.store(on, Relaxed);
        if let Status::Ready { synced } = &mut *self.status.lock().unwrap() {
            *synced = None;
        }
        if on {
            self.done_once = false;
        }
    }

    /// Called from the shell's loop: with RomM set up, Wi-Fi up (`wifi_up`, a sysfs read) and `on` (a handheld with
    /// Wi-Fi), one run on its own thread: the list, then the saves (when the sync is on). Nothing at all otherwise.
    pub fn tick(&mut self, on: bool, data_dir: &Path, sd: &Path, local: &[pocket_ui::library::System], wifi_up: &dyn Fn() -> bool, net: impl FnOnce(&Config) -> Box<dyn Net>) {
        let Some(cfg) = self.config.clone() else { return };
        if !on || self.busy() || self.done_once || crate::savecare::pending(data_dir) || !crate::memory::network() {
            return;
        }
        if !wifi_up() {
            if self.status() != Status::NoWifi && !matches!(self.status(), Status::Ready { .. }) {
                *self.status.lock().unwrap() = Status::NoWifi;
                self.fresh.store(true, Relaxed);
            }
            return;
        }
        self.done_once = true;
        self.runs += 1;
        self.stop = Arc::new(AtomicBool::new(false));
        let net = net(&cfg);
        let roms = sd.join("Roms");
        let systems = card_systems(&roms);
        let local = local.to_vec();
        let (status, list, fresh, busy, stop, gate, on_saves, data, saves_root) =
            (self.status.clone(), self.list.clone(), self.fresh.clone(), self.busy.clone(), self.stop.clone(), self.gate.clone(), self.saves_on.clone(), data_dir.to_path_buf(), crate::knows::saves_root(sd));
        let choose = self.choose.clone();
        busy.store(true, Relaxed);
        *status.lock().unwrap() = Status::Reading;
        fresh.store(true, Relaxed);
        let started = std::thread::Builder::new().name("romm".into()).stack_size(192 * 1024).spawn(move || {
            crate::updui::lowest_priority();
            let set = |s: Status| {
                *status.lock().unwrap() = s;
                fresh.store(true, Relaxed);
            };
            match fetch_list(net.as_ref(), &cfg.server, &systems, &|| stop.load(Relaxed)) {
                Err(f) => {
                    crate::log(&format!("romm: the list not read: {f:?}"));
                    set(Status::Failed(f));
                }
                Ok(l) => {
                    crate::log(&format!("romm: {} games on the server for this card ({} left there)", l.games.len(), l.skipped));
                    let synced = on_saves.load(Relaxed).then(|| {
                        let games = matched(&l, &local);
                        set(Status::Syncing { done: 0, total: games.len() });
                        let wanted = || on_saves.load(Relaxed) && !stop.load(Relaxed);
                        let s = sync_saves(net.as_ref(), &cfg, &data, &saves_root, &games, &gate, &wanted);
                        crate::log(&format!("romm: saves {s:?}"));
                        s
                    });
                    *list.lock().unwrap() = Some(l);
                    *choose.lock().unwrap() = waiting_choices(&data);
                    set(Status::Ready { synced });
                }
            }
            drop(net);
            drop(local);
            crate::trim_heap();
            busy.store(false, Relaxed);
            fresh.store(true, Relaxed);
        });
        if started.is_err() {
            self.busy.store(false, Relaxed);
        }
    }

    /// Starts the download of `game` into its folder of the card (one at a time). False: one runs already, or the card
    /// has no folder for its system.
    pub fn start_download(&mut self, game: Remote, sd: &Path, local: &[pocket_ui::library::System], net: Box<dyn Net>) -> bool {
        if !crate::memory::network() { return false; }
        let Some(cfg) = self.config.clone() else { return false };
        if self.download.as_ref().is_some_and(|d| d.result.lock().unwrap().is_none()) {
            return false;
        }
        let Some(dir) = folder_for(&sd.join("Roms"), &game.system, local) else { return false };
        let progress = Arc::new(pocket_ui::romm::Progress::default());
        let result: Arc<Mutex<Option<Result<PathBuf, Failure>>>> = Default::default();
        let (p, r, fresh, g) = (progress.clone(), result.clone(), self.fresh.clone(), game.clone());
        let started = std::thread::Builder::new().name("romm-download".into()).stack_size(128 * 1024).spawn(move || {
            crate::updui::lowest_priority();
            let entry = pocket_ui::romm::Entry { id: g.id, system: g.system.clone(), file: g.file.clone(), name: g.name.clone(), size: g.size, parts: Vec::new(), launch: None, cover: None, cover_url: None, summary: None };
            let dest = dir.join(&g.file);
            crate::log(&format!("romm: downloading {} ({} bytes) to {}", g.file, g.size, dir.display()));
            // RomM's MD5 of the file: a part left by another build of the game is started again, never continued.
            let md5s: Vec<(String, String)> = g.md5.iter().map(|m| (g.file.clone(), m.clone())).collect();
            let got = pocket_ui::romm::download_installed(net.as_ref(), &cfg.server, "", &entry, &md5s, &dest, &p).map(|_| dest);
            crate::log(&format!("romm: download of {}: {}", g.file, if got.is_ok() { "done".to_string() } else { format!("{got:?}") }));
            *r.lock().unwrap() = Some(got);
            fresh.store(true, Relaxed);
        });
        if started.is_err() {
            return false;
        }
        self.download = Some(Download { game, progress, result });
        true
    }

    /// The running download stops (B on its row, Wi-Fi gone): the part stays for the next try.
    pub fn stop_download(&self) {
        if let Some(d) = &self.download {
            d.progress.stop.store(true, Relaxed);
        }
    }

    /// The tests: a download that finished with `path`, said to the shelf as RomM's thread says it.
    #[cfg(test)]
    pub fn finished_download(&mut self, game: Remote, path: PathBuf) {
        self.download = Some(Download { game, progress: Default::default(), result: Arc::new(Mutex::new(Some(Ok(path)))) });
        self.fresh.store(true, Relaxed);
    }

    /// A finished download: its game's file on the card (once), to put on the shelf.
    pub fn take_downloaded(&mut self) -> Option<(Remote, PathBuf)> {
        let d = self.download.as_ref()?;
        let path = match &*d.result.lock().unwrap() {
            Some(Ok(p)) => p.clone(),
            _ => return None,
        };
        let d = self.download.take()?;
        Some((d.game, path))
    }
}

#[cfg(test)]
pub mod mock {
    //! A RomM in a thread on 127.0.0.1 for the tests: the few endpoints the mini asks, with the sign-in checked.
    use std::collections::HashMap;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;
    use std::sync::{Arc, Mutex};

    #[derive(Default)]
    pub struct State {
        /// The header every request must carry.
        pub auth: String,
        pub platforms: String,
        /// The list's pages by platform id: the games' JSON.
        pub roms: HashMap<u64, Vec<String>>,
        /// The game files by RomM id.
        pub files: HashMap<u64, Vec<u8>>,
        /// Saves: (id, rom id, bytes, updated_at).
        pub saves: Vec<(u64, u64, Vec<u8>, String)>,
        /// Every request line.
        pub seen: Vec<String>,
        /// A download is cut after this many bytes (Wi-Fi gone), once.
        pub cut_after: Option<usize>,
    }

    pub struct Server {
        pub url: String,
        pub state: Arc<Mutex<State>>,
    }

    fn reply(s: &mut std::net::TcpStream, status: u16, headers: &str, body: &[u8]) {
        let _ = write!(s, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n", body.len());
        let _ = s.write_all(body);
    }

    pub fn start(state: State) -> Server {
        let l = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", l.local_addr().unwrap());
        let state = Arc::new(Mutex::new(state));
        let st = state.clone();
        std::thread::spawn(move || {
            for c in l.incoming() {
                let Ok(mut c) = c else { continue };
                let mut r = BufReader::new(c.try_clone().unwrap());
                let mut line = String::new();
                if r.read_line(&mut line).is_err() {
                    continue;
                }
                let mut headers = HashMap::new();
                loop {
                    let mut h = String::new();
                    if r.read_line(&mut h).is_err() || h.trim().is_empty() {
                        break;
                    }
                    if let Some((k, v)) = h.split_once(':') {
                        headers.insert(k.trim().to_ascii_lowercase(), v.trim().to_string());
                    }
                }
                let len: usize = headers.get("content-length").and_then(|v| v.parse().ok()).unwrap_or(0);
                let mut body = vec![0; len];
                let _ = r.read_exact(&mut body);
                let mut s = st.lock().unwrap();
                s.seen.push(line.trim().to_string());
                if headers.get("authorization") != Some(&s.auth) {
                    drop(s);
                    reply(&mut c, 401, "", b"{}");
                    continue;
                }
                let mut parts = line.split_whitespace();
                let (method, target) = (parts.next().unwrap_or(""), parts.next().unwrap_or("").to_string());
                let (path, query) = target.split_once('?').unwrap_or((&target, ""));
                let q = |k: &str| query.split('&').find_map(|p| p.strip_prefix(&format!("{k}="))).unwrap_or("").to_string();
                match (method, path) {
                    ("GET", "/api/platforms") => {
                        let b = s.platforms.clone();
                        drop(s);
                        reply(&mut c, 200, "", b.as_bytes());
                    }
                    ("GET", "/api/roms") => {
                        let id: u64 = q("platform_ids").parse().unwrap_or(0);
                        let (off, lim): (usize, usize) = (q("offset").parse().unwrap_or(0), q("limit").parse().unwrap_or(50));
                        let all = s.roms.get(&id).cloned().unwrap_or_default();
                        let items: Vec<String> = all.iter().skip(off).take(lim).cloned().collect();
                        let b = format!("{{\"items\":[{}],\"total\":{}}}", items.join(","), all.len());
                        drop(s);
                        reply(&mut c, 200, "", b.as_bytes());
                    }
                    ("GET", "/api/saves") => {
                        let rom: u64 = q("rom_id").parse().unwrap_or(0);
                        let rows: Vec<String> = s
                            .saves
                            .iter()
                            .filter(|(_, r, _, _)| *r == rom)
                            .map(|(id, _, b, t)| format!("{{\"id\":{id},\"file_size_bytes\":{},\"updated_at\":\"{t}\",\"content_hash\":\"{}\",\"slot\":\"autosave\"}}", b.len(), pocket_ui::md5::hex(b)))
                            .collect();
                        drop(s);
                        reply(&mut c, 200, "", format!("[{}]", rows.join(",")).as_bytes());
                    }
                    ("POST", "/api/saves") => {
                        let rom: u64 = q("rom_id").parse().unwrap_or(0);
                        // The file between the part's headers and its boundary.
                        let at = body.windows(4).position(|w| w == b"\r\n\r\n").map_or(0, |p| p + 4);
                        let end = body.windows(4).rposition(|w| w == b"\r\n--").unwrap_or(body.len());
                        let bytes = body[at..end].to_vec();
                        let id = s.saves.iter().map(|(i, ..)| *i).max().unwrap_or(100) + 1;
                        s.saves.push((id, rom, bytes, "2030-01-01T00:00:00Z".into()));
                        drop(s);
                        reply(&mut c, 200, "", format!("{{\"id\":{id}}}").as_bytes());
                    }
                    // A game's own page, as RomM 5.4 answers it (no save channels: the `autosave` slot is used).
                    ("GET", p) if p.starts_with("/api/roms/") && !p.contains("/content") => {
                        let id: u64 = p.trim_start_matches("/api/roms/").parse().unwrap_or(0);
                        drop(s);
                        reply(&mut c, 200, "", format!("{{\"id\":{id}}}").as_bytes());
                    }
                    ("GET", p) if p.starts_with("/api/saves/") && p.ends_with("/content") => {
                        let id: u64 = p.trim_start_matches("/api/saves/").trim_end_matches("/content").parse().unwrap_or(0);
                        let b = s.saves.iter().find(|(i, ..)| *i == id).map(|(_, _, b, _)| b.clone());
                        drop(s);
                        match b {
                            Some(b) => reply(&mut c, 200, "", &b),
                            None => reply(&mut c, 404, "", b""),
                        }
                    }
                    ("GET", p) if p.starts_with("/api/roms/") && p.contains("/content/") => {
                        let id: u64 = p.trim_start_matches("/api/roms/").split('/').next().and_then(|n| n.parse().ok()).unwrap_or(0);
                        let Some(file) = s.files.get(&id).cloned() else {
                            drop(s);
                            reply(&mut c, 404, "", b"");
                            continue;
                        };
                        let from: usize = headers.get("range").and_then(|r| r.strip_prefix("bytes=")?.trim_end_matches('-').parse().ok()).unwrap_or(0);
                        let cut = s.cut_after.take();
                        drop(s);
                        let rest = &file[from.min(file.len())..];
                        let status = if from > 0 { 206 } else { 200 };
                        match cut {
                            // The connection goes in the middle: the length said, fewer bytes sent.
                            Some(n) => {
                                let _ = write!(c, "HTTP/1.1 {status} X\r\nContent-Length: {}\r\nConnection: close\r\n\r\n", rest.len());
                                let _ = c.write_all(&rest[..n.min(rest.len())]);
                                let _ = c.flush();
                            }
                            None => reply(&mut c, status, "", rest),
                        }
                    }
                    _ => {
                        drop(s);
                        reply(&mut c, 404, "", b"");
                    }
                }
            }
        });
        Server { url, state }
    }

    pub fn rom_json(id: u64, file: &str, name: &str, bytes: &[u8]) -> String {
        format!(
            "{{\"id\":{id},\"fs_name\":\"{file}\",\"name\":\"{name}\",\"fs_size_bytes\":{},\"summary\":\"A long text the mini never keeps.\",\"files\":[{{\"file_name\":\"{file}\",\"md5_hash\":\"{}\"}}]}}",
            bytes.len(),
            pocket_ui::md5::hex(bytes)
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mini-romm-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn gba(sd: &Path, files: &[(&str, &[u8])]) -> Vec<pocket_ui::library::System> {
        let dir = sd.join("Roms/GBA");
        std::fs::create_dir_all(&dir).unwrap();
        for (f, b) in files {
            std::fs::write(dir.join(f), b).unwrap();
        }
        crate::library::scan(&sd.join("Roms"))
    }

    /// The server with two GBA games (one of them on the card) and one game of several files.
    fn server(auth: &str) -> mock::Server {
        let mut st = mock::State { auth: auth.into(), ..Default::default() };
        st.platforms = r#"[{"id":7,"slug":"gba","fs_slug":"gba","name":"Game Boy Advance","rom_count":3},{"id":9,"slug":"switch","fs_slug":"switch","name":"Switch","rom_count":5}]"#.into();
        st.roms.insert(
            7,
            vec![
                mock::rom_json(1, "Golden Sun.gba", "Golden Sun", b"GOLDEN-SUN-ROM"),
                mock::rom_json(2, "Mother 3.gba", "Mother 3", &[7u8; 100_000]),
                r#"{"id":3,"fs_name":"Disc Game","has_multiple_files":true,"files":[]}"#.into(),
            ],
        );
        st.files.insert(2, vec![7u8; 100_000]);
        mock::start(st)
    }

    #[test]
    fn no_answer_keeps_its_reason() {
        let transport = |e: ureq::Error| match e {
            ureq::Error::Transport(t) => t,
            e => panic!("{e:?}"),
        };
        // As rustls hands it to ureq.
        let untrusted = std::io::Error::new(std::io::ErrorKind::InvalidData, "invalid peer certificate: UnknownIssuer");
        assert_eq!(why(&transport(untrusted.into())), Failure::Untrusted);
        assert_eq!(why(&transport(std::io::Error::from(std::io::ErrorKind::TimedOut).into())), Failure::Unreachable);
        // RFC 6761: `.invalid` never has an address. Without a network around the test it is the network that is missing.
        let nobody = transport(ureq::get("http://romm.invalid/").call().unwrap_err());
        assert_eq!(why(&nobody), pocket_ui::romm_net::name_not_found(pocket_ui::romm_net::has_route()));
        let net = Https::new(&Config { server: String::new(), auth: Auth::Token("t".into()), device_id: None });
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        assert_eq!(fetch_list(&net, &format!("http://127.0.0.1:{port}"), &["gba"], &|| false), Err(Failure::Unreachable));
    }

    #[test]
    fn the_config_takes_a_token_or_a_user_and_never_shows_either() {
        let d = temp("config");
        assert_eq!(config(&d), None, "nothing set up: nothing goes online");
        std::fs::write(d.join(CONFIG_FILE), r#"{"server": "192.168.1.20:8080/", "token": "rmm_SECRET"}"#).unwrap();
        let c = config(&d).unwrap();
        assert_eq!(c.server, "http://192.168.1.20:8080");
        assert_eq!(c.auth, Auth::Token("rmm_SECRET".into()));
        std::fs::write(d.join(CONFIG_FILE), r#"{"url": "https://romm.example.com", "user": "player", "password": "pässword"}"#).unwrap();
        let c = config(&d).unwrap();
        assert_eq!(c.auth, Auth::Basic(base64("player:pässword".as_bytes())));
        assert_eq!(base64(b"Aladdin:open sesame"), "QWxhZGRpbjpvcGVuIHNlc2FtZQ==");
        assert_eq!((base64(b"a"), base64(b"ab"), base64(b"abc")), ("YQ==".into(), "YWI=".into(), "YWJj".into()));
        let shown = format!("{c:?}");
        assert!(!shown.contains("pässword") && !shown.contains("cGxheWVy"), "{shown}");
        std::fs::write(d.join(CONFIG_FILE), r#"{"server": "x.example", "user": "player"}"#).unwrap();
        assert_eq!(config(&d), None, "a user without a password is no sign-in");
        // The big pocket-ui's pairing brings the device it is on RomM.
        std::fs::remove_file(d.join(CONFIG_FILE)).unwrap();
        let paired = pocket_ui::romm::Account { server: "http://nas:8080".into(), user: "sam".into(), device_id: Some("d-1".into()), saves: true };
        pocket_ui::romm::save_account(&d, &paired, "example_token_0123456789abcdef").unwrap();
        assert_eq!(config(&d).unwrap().device_id.as_deref(), Some("d-1"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_list_is_read_signed_in_and_says_which_games_are_not_on_the_card() {
        let sd = temp("list");
        let local = gba(&sd, &[("Golden Sun.gba", b"GOLDEN-SUN-ROM")]);
        let cfg = Config { server: String::new(), auth: Auth::Basic(base64(b"player:pw")), device_id: None };
        // What RomM gets for user player, password pw (RFC 7617), written out: not made by the code under test.
        let srv = server("Basic cGxheWVyOnB3");
        let cfg = Config { server: srv.url.clone(), ..cfg };
        let net = Https::new(&cfg);
        let list = fetch_list(&net, &cfg.server, &card_systems(&sd.join("Roms")), &|| false).unwrap();
        assert_eq!(list.games.iter().map(|g| g.file.as_str()).collect::<Vec<_>>(), ["Golden Sun.gba", "Mother 3.gba"]);
        assert_eq!(list.skipped, 6, "the game of several files and the platform the card has no folder for stay there");
        assert_eq!(missing(&list, &local).iter().map(|g| g.name.as_str()).collect::<Vec<_>>(), ["Mother 3"]);
        assert_eq!(matched(&list, &local).len(), 1);
        // Signed in wrong: RomM says no, and that is what the page says.
        let bad = Https::new(&Config { server: srv.url.clone(), auth: Auth::Token("wrong".into()), device_id: None });
        assert_eq!(fetch_list(&bad, &srv.url, &["gba"], &|| false), Err(Failure::SignedOut));
        std::fs::remove_dir_all(&sd).unwrap();
    }

    fn save_dir(sd: &Path, name: &str) -> PathBuf {
        let core = sd.join("RetroArch/.retroarch/cores/gpsp_libretro.so");
        std::fs::create_dir_all(core.parent().unwrap()).unwrap();
        std::fs::write(core, b"core").unwrap();
        let d = crate::core::resolver::Resolver::new(sd, &sd.join(".pocket-mini")).unwrap().selected("gba", &sd.join("Roms/GBA").join(name)).unwrap().saves;
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn set_time(p: &Path, t: u64) {
        std::fs::File::options().write(true).open(p).unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(t)).unwrap();
    }

    #[test]
    fn rc3_network_call_allows_game_start_and_rechecks_clock() {
        struct Probe<'a>(&'a Path, &'a Path, &'a Path, AtomicBool);
        impl Net for Probe<'_> {
            fn call(&self, _: &str, _: &str, _: Option<&str>, _: Option<&str>) -> Answer {
                let _player = crate::savecare::ready(self.0, self.1).expect("start during network request");
                std::fs::write(self.2.with_extension("rtc"), b"CLOCK").unwrap();
                self.3.store(true, Relaxed);
                Answer::none()
            }
            fn fetch(&self, _: &str, _: &str, _: &Path, _: u64, _: &AtomicBool, _: &(dyn Fn(u64) + Sync)) -> Fetched {
                panic!()
            }
        }
        let sd = temp("network-start");
        let data = sd.join(".pocket-mini");
        let local = gba(&sd, &[("Golden Sun.gba", b"GOLDEN-SUN-ROM")]);
        let auth = Auth::Token("tok".into());
        let srv = server(&auth.header());
        let cfg = Config { server: srv.url.clone(), auth, device_id: None };
        let list = fetch_list(&Https::new(&cfg), &cfg.server, &["gba"], &|| false).unwrap();
        let games = matched(&list, &local);
        let save = save_dir(&sd, "Golden Sun.gba").join("Golden Sun.srm");
        std::fs::write(&save, b"ORIGINAL").unwrap();
        let probe = Probe(&sd, &data, &save, AtomicBool::new(false));
        sync_saves(&probe, &cfg, &data, &crate::knows::saves_root(&sd), &games, &Gate::default(), &|| true);
        assert!(probe.3.load(Relaxed));
        let resolver = crate::core::resolver::Resolver::new(&sd, &data).unwrap();
        let place = CardPlace {
            local: MiniPlace { save: save.clone(), states: sd.join("states") },
            sd: &sd, data: &data, rom: &games[0].1, system: "gba", resolver: &resolver,
            wanted: &|| true, installing: Default::default(),
        };
        assert!(place.install(b"SERVER", 0, &|| Ok(())).is_err());
        assert!(!place.local.bak().exists());
        assert_eq!(std::fs::read(save).unwrap(), b"ORIGINAL");
        std::fs::remove_dir_all(sd).unwrap();
    }

    #[test]
    fn a_save_and_its_time_are_one_locked_write() {
        let sd = temp("save-time");
        let data = sd.join(".pocket-mini");
        gba(&sd, &[("Golden Sun.gba", b"GOLDEN-SUN-ROM")]);
        let rom = sd.join("Roms/GBA/Golden Sun.gba");
        let save = save_dir(&sd, "Golden Sun.gba").join("Golden Sun.srm");
        let resolver = crate::core::resolver::Resolver::new(&sd, &data).unwrap();
        std::fs::write(&save, b"ORIGINAL").unwrap();
        set_time(&save, 1_700_000_000);
        let place = CardPlace {
            local: MiniPlace { save: save.clone(), states: sd.join("states") },
            sd: &sd, data: &data, rom: &rom, system: "gba", resolver: &resolver,
            wanted: &|| true, installing: Default::default(),
        };
        let in_use = || {
            assert!(crate::savecare::ready(&sd, &data).is_err(), "a game could start during the write");
            assert!(place.read().unwrap().is_some(), "the sync reads the save again under the same lock");
        };
        assert!(place.install(b"SERVER", 1_800_000_000, &|| { in_use(); Err("stop".into()) }).is_err());
        assert_eq!(place.read().unwrap(), Some((b"ORIGINAL".to_vec(), 1_700_000_000)));
        drop(crate::savecare::ready(&sd, &data).expect("the refused write lets go of the card"));

        place.install(b"SERVER", 1_800_000_000, &|| { in_use(); Ok(()) }).unwrap();
        assert_eq!(place.read().unwrap(), Some((b"SERVER".to_vec(), 1_800_000_000)));
        drop(crate::savecare::ready(&sd, &data).expect("the write lets go of the card"));
        std::fs::remove_dir_all(sd).unwrap();
    }

    #[test]
    fn rc2_romm_refuses_clock_pairs_and_unresolved_recovery() {
        let sd = temp("pair");
        let data = sd.join(".pocket-mini");
        let local = gba(&sd, &[("Golden Sun.gba", b"GOLDEN-SUN-ROM")]);
        let auth = Auth::Token("tok".into());
        let srv = server(&auth.header());
        let cfg = Config { server: srv.url.clone(), auth, device_id: None };
        let net = Https::new(&cfg);
        let list = fetch_list(&net, &cfg.server, &["gba"], &|| false).unwrap();
        let games = matched(&list, &local);
        let save = save_dir(&sd, "Golden Sun.gba").join("Golden Sun.srm");
        std::fs::write(&save, b"ORIGINAL").unwrap();
        std::fs::write(save.with_extension("rtc"), b"CLOCK").unwrap();
        let run = || sync_saves(&net, &cfg, &data, &crate::knows::saves_root(&sd), &games, &Gate::default(), &|| true);
        assert_eq!(run().waiting, 1);
        std::fs::remove_file(save.with_extension("rtc")).unwrap();
        std::fs::write(data.join("restore-journal.json"), b"broken").unwrap();
        assert_eq!(run().waiting, 1);
        assert!(srv.state.lock().unwrap().saves.is_empty());
        assert_eq!(std::fs::read(save).unwrap(), b"ORIGINAL");
        std::fs::remove_dir_all(sd).unwrap();
    }

    #[test]
    fn saves_go_up_come_down_with_a_backup_and_two_played_apart_keep_both() {
        let sd = temp("saves");
        let data = sd.join(".pocket-mini");
        let local = gba(&sd, &[("Golden Sun.gba", b"GOLDEN-SUN-ROM")]);
        let cfg = Config { server: String::new(), auth: Auth::Token("tok".into()), device_id: Some("d-mini".into()) };
        let srv = server(&cfg.auth.header());
        let cfg = Config { server: srv.url.clone(), ..cfg };
        let net = Https::new(&cfg);
        let list = fetch_list(&net, &cfg.server, &["gba"], &|| false).unwrap();
        let games = matched(&list, &local);
        let save = save_dir(&sd, "Golden Sun.gba").join("Golden Sun.srm");
        let gate = Gate::default();
        let root = crate::knows::saves_root(&sd);
        let run = || sync_saves(&net, &cfg, &data, &root, &games, &gate, &|| true);

        let player_backup = crate::core::saves::with_suffix(&save, ".bak");
        std::fs::write(&player_backup, b"Player original").unwrap();
        // 1. Played here only: it goes up.
        std::fs::write(&save, b"SAVE-ONE").unwrap();
        set_time(&save, 1_800_000_000);
        let twin = sd.join("Roms/GBA/Other/Golden Sun.gba");
        std::fs::create_dir_all(twin.parent().unwrap()).unwrap();
        std::fs::write(&twin, b"another game").unwrap();
        assert_eq!(run().failed, 1);
        assert!(srv.state.lock().unwrap().saves.is_empty());
        std::fs::remove_file(twin).unwrap();
        let other = root.join("saves/mGBA/Golden Sun.srm");
        std::fs::create_dir_all(other.parent().unwrap()).unwrap();
        std::fs::write(&other, b"OTHER").unwrap();
        set_time(&other, 2_000_000_000);
        assert_eq!(run().sent, 1);
        assert_eq!(srv.state.lock().unwrap().saves.last().unwrap().2, b"SAVE-ONE");
        assert!(srv.state.lock().unwrap().seen.iter().any(|l| l.starts_with("POST /api/saves?") && l.contains("device_id=d-mini")), "RomM can refuse an upload over a save this device hasn't seen");
        assert_eq!(run().same, 1, "the same on both sides: nothing moves");

        // 2. Played on another handheld: RomM's comes down, ours first copied to .romm-local.bak.
        srv.state
            .lock()
            .unwrap()
            .saves
            .push((500, 1, b"SAVE-TWO-FROM-THE-BRICK".to_vec(), "2030-06-01T00:00:00Z".into()));
        assert_eq!(run().fetched, 1);
        assert_eq!(std::fs::read(&save).unwrap(), b"SAVE-TWO-FROM-THE-BRICK");
        let place = MiniPlace { save: save.clone(), states: root.join("states") };
        assert_eq!(std::fs::read(place.bak()).unwrap(), b"SAVE-ONE", "the save that was replaced is kept");

        // 3. Played apart on both sides: the newer (RomM's, 2031) wins; ours is kept as .romm-local.bak.
        std::fs::write(&save, b"SAVE-THREE-HERE").unwrap();
        set_time(&save, 1_900_000_000);
        srv.state.lock().unwrap().saves.push((501, 1, b"SAVE-THREE-THERE".to_vec(), "2031-01-01T00:00:00Z".into()));
        assert_eq!(run().kept, 1);
        assert_eq!(std::fs::read(&save).unwrap(), b"SAVE-THREE-THERE");
        assert_eq!(std::fs::read(other).unwrap(), b"OTHER");
        assert_eq!(std::fs::read(player_backup).unwrap(), b"Player original");
        assert_eq!(std::fs::read(place.bak()).unwrap(), b"SAVE-THREE-HERE", "the one that lost is never lost");
        assert!(!std::fs::read_dir(save.parent().unwrap()).unwrap().flatten().any(|e| e.file_name().to_string_lossy().contains(".tmp")), "no half file left");
        std::fs::remove_dir_all(&sd).unwrap();
    }

    #[test]
    fn no_save_is_written_once_a_game_starts_and_another_dump_keeps_its_own_save() {
        let sd = temp("gate");
        let data = sd.join(".pocket-mini");
        let local = gba(&sd, &[("Golden Sun.gba", b"GOLDEN-SUN-ROM"), ("Mother 3.gba", b"A FAN TRANSLATION")]);
        let cfg = Config { server: String::new(), auth: Auth::Token("tok".into()), device_id: None };
        let srv = server(&cfg.auth.header());
        let cfg = Config { server: srv.url.clone(), ..cfg };
        let net = Https::new(&cfg);
        let list = fetch_list(&net, &cfg.server, &["gba"], &|| false).unwrap();
        let games = matched(&list, &local);
        let dir = save_dir(&sd, "Golden Sun.gba");
        std::fs::write(dir.join("Golden Sun.srm"), b"MINE").unwrap();
        std::fs::write(save_dir(&sd, "Mother 3.gba").join("Mother 3.srm"), b"MINE TOO").unwrap();
        srv.state.lock().unwrap().saves.push((500, 1, b"THEIRS".to_vec(), "2030-06-01T00:00:00Z".into()));
        let r = Romm { config: Some(cfg.clone()), ..Romm::default() };
        r.before_game();
        let s = sync_saves(&net, &cfg, &data, &crate::knows::saves_root(&sd), &games, &r.gate, &|| true);
        assert_eq!(std::fs::read(dir.join("Golden Sun.srm")).unwrap(), b"MINE", "a game starts: nothing written");
        assert_eq!(s.other_file, 1, "Mother 3 here is another file than RomM's: its save stays its own");
        assert_eq!(s.waiting, 1);
        std::fs::remove_dir_all(&sd).unwrap();
    }

    #[test]
    fn a_game_comes_down_whole_or_not_at_all_and_goes_on_after_wi_fi_came_back() {
        let sd = temp("download");
        let local = gba(&sd, &[("Golden Sun.gba", b"GOLDEN-SUN-ROM")]);
        let cfg = Config { server: String::new(), auth: Auth::Token("tok".into()), device_id: None };
        let srv = server(&cfg.auth.header());
        let cfg = Config { server: srv.url.clone(), ..cfg };
        let mut r = Romm { config: Some(cfg.clone()), ..Romm::default() };
        let list = fetch_list(&Https::new(&cfg), &cfg.server, &["gba"], &|| false).unwrap();
        let mother = missing(&list, &local).remove(0);
        // Wi-Fi goes after 30 000 of 100 000 bytes.
        srv.state.lock().unwrap().cut_after = Some(30_000);
        let wait = |r: &Romm| {
            let t0 = std::time::Instant::now();
            while r.download.as_ref().is_some_and(|d| d.result.lock().unwrap().is_none()) && t0.elapsed() < std::time::Duration::from_secs(20) {
                std::thread::sleep(std::time::Duration::from_millis(20));
            }
        };
        assert!(r.start_download(mother.clone(), &sd, &local, Box::new(Https::new(&cfg))));
        wait(&r);
        let dest = sd.join("Roms/GBA/Mother 3.gba");
        assert!(r.take_downloaded().is_none());
        assert!(!dest.exists(), "never a half game in the games' folder");
        let part = sd.join("Roms/GBA/.pocket-ui-romm/2/Mother 3.gba.part");
        assert_eq!(std::fs::metadata(&part).unwrap().len(), 30_000, "the part stays for the next try");
        assert!(crate::library::scan(&sd.join("Roms"))[0].games.len() == 1, "the part is not a game on the shelf");
        // Again: from byte 30 000 on (a range request), then one rename into place.
        assert!(r.start_download(mother, &sd, &local, Box::new(Https::new(&cfg))));
        wait(&r);
        let (g, path) = r.take_downloaded().expect("downloaded");
        assert_eq!((g.id, path.clone()), (2, dest.clone()));
        assert_eq!(std::fs::read(&dest).unwrap(), vec![7u8; 100_000]);
        assert!(!sd.join("Roms/GBA/.pocket-ui-romm").exists(), "the hidden folder goes");
        assert!(srv.state.lock().unwrap().seen.iter().filter(|l| l.contains("/content/")).count() == 2);
        std::fs::remove_dir_all(&sd).unwrap();
    }

    #[test]
    fn with_wi_fi_off_on_the_mini_v4_or_without_a_server_nothing_is_asked() {
        let sd = temp("zero");
        let data = sd.join(".pocket-mini");
        std::fs::create_dir_all(&data).unwrap();
        let local = gba(&sd, &[("Golden Sun.gba", b"GOLDEN-SUN-ROM")]);
        let srv = server("Bearer tok");
        let net_made = std::sync::atomic::AtomicUsize::new(0);
        let mk = |c: &Config| -> Box<dyn Net> {
            net_made.fetch_add(1, Relaxed);
            Box::new(Https::new(c))
        };
        // No romm.json: not even Wi-Fi is asked.
        let mut r = Romm::load(&data);
        r.tick(true, &data, &sd, &local, &|| panic!("Wi-Fi asked without a server"), mk);
        assert_eq!(r.status(), Status::NotSetUp);
        std::fs::write(data.join(CONFIG_FILE), format!(r#"{{"server":"{}","token":"tok"}}"#, srv.url)).unwrap();
        let mut r = Romm::load(&data);
        // The Mini v4 (no Wi-Fi chip: `on` false) and Wi-Fi off.
        r.tick(false, &data, &sd, &local, &|| true, mk);
        r.tick(true, &data, &sd, &local, &|| false, mk);
        assert_eq!((r.runs, net_made.load(Relaxed)), (0, 0));
        assert_eq!(r.status(), Status::NoWifi);
        assert!(srv.state.lock().unwrap().seen.is_empty(), "not one request");
        // Wi-Fi up: one run, the list read, the saves looked at.
        r.tick(true, &data, &sd, &local, &|| true, mk);
        let t0 = std::time::Instant::now();
        while r.busy() && t0.elapsed() < std::time::Duration::from_secs(20) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert!(matches!(r.status(), Status::Ready { synced: Some(_) }), "{:?}", r.status());
        assert_eq!(r.missing(&local).len(), 1);
        r.tick(true, &data, &sd, &local, &|| true, mk);
        assert_eq!(r.runs, 1, "one run per start of the app");
        std::fs::remove_dir_all(&sd).unwrap();
    }
}
