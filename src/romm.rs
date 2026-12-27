//! RomM as a source of games (Settings → Games → RomM, docs/user/romm.md, docs/ROMM.md): the games on the player's own RomM
//! server stand on the shelf beside the ones on the card. The first start of one downloads it, with its progress on screen;
//! from then on it is a file on the card like every other game.
//!
//! * **Pairing.** The player types the server's address once. Then RomM's own device flow (RomM 5.0 and newer): the Pocket
//!   asks for a code ([`device_init`]), shows it with a QR code of RomM's approval page, and asks again every few seconds
//!   ([`device_poll`]) until the player approved it on their phone. Older servers (4.8 and newer) pair with the 8-digit code
//!   of a Client API Token instead ([`exchange_code`]). Either way the Pocket keeps a token, never a password: `token` in
//!   `<data>/romm/`, readable by its owner only ([`crate::secret::write_private`]), never logged, never on a command line.
//! * **The list.** [`fetch_catalog`] reads the server's platforms and their games and keeps what this Pocket can play in
//!   `<data>/romm/catalog.json` ([`Catalog`]): RomM's id, our system, the file (or the files of a game in a folder), its
//!   name and size, the cover's address. Platforms we have no system for are counted, not listed.
//! * **The shelf.** [`shelf_games`] gives `library::load_with` the server's games of a system that are not on the card,
//!   each at the path its file will have once it is downloaded (`<system folder>/<file>`). So favourites, play history,
//!   hidden games and covers key it the same before and after the download, and nothing on the shelf moves when it lands.
//! * **The download.** [`download`]: a check of the free space first, then the file into a hidden folder beside where it
//!   goes (`<system folder>/.pocket-ui-romm/`), resumed where it stopped when it broke off, its size checked, and one
//!   rename into place that never replaces a file. A game in a folder (a disc's `.cue` and its tracks) downloads file by
//!   file into its folder, which is renamed into place when all are there.
//!
//! Every function here that talks to the server or touches a file blocks: a worker's job, never the UI thread. The HTTP is
//! `romm_net`'s: the system's curl on Linux, Android's own HTTPS and a small plain-HTTP client on Android.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use serde::{Deserialize, Serialize};

pub use crate::romm_net::{Answer, Net};

/// The folder under the data folder with the account, the token and the list.
pub const DIR: &str = "romm";
const ACCOUNT_FILE: &str = "account.json";
const TOKEN_FILE: &str = "token";
const CATALOG_FILE: &str = "catalog.json";
const DEVICE_ID_FILE: &str = "device-id";
/// Hidden folder in a system's folder where downloads grow before they are renamed into place.
pub const PARTS_DIR: &str = ".pocket-ui-romm";
/// What the Pocket asks RomM to allow: read the games, their platforms and files, and who it is signed in as; keep its
/// saves (`assets.write`, with this Pocket named as their device: `devices.read`, `devices.write`; `romm_saves`); read
/// its BIOS files (`firmware.read`, `romm_bios`).
pub const SCOPES: &[&str] = &["me.read", "roms.read", "platforms.read", "assets.read", "assets.write", "devices.read", "devices.write", crate::romm_bios::SCOPE];
/// What saves need of [`SCOPES`]: a pairing RomM gave less is one that only reads.
pub const SAVE_SCOPES: &[&str] = &["assets.read", "assets.write", "devices.write"];
/// Space left free on the card after a download: saves, states and screenshots still need room.
pub const RESERVE: u64 = 64 << 20;
/// Games asked for per request while the list is read.
const PAGE: usize = 500;
/// The most games the list keeps (a server with more shows the first ones by name and says so).
pub const MAX_GAMES: usize = 50_000;
/// Systems RomM names in its own way that `layouts::system_ids` doesn't know by those names.
const EXTRA_SLUGS: &[(&str, &str)] = &[
    ("neogeoaes", "neogeo"),
    ("neogeomvs", "neogeo"),
    ("neo-geo-pocket", "ngp"),
    ("neo-geo-pocket-color", "ngpc"),
    ("wonderswan-color", "wonderswancolor"),
    ("virtualboy", "virtualboy"),
    ("pokemon-mini", "pokemini"),
    ("turbografx-cd", "pcenginecd"),
    ("sfam", "sfc"),
    ("new-nintendo-3ds", "3ds"),
    // NEC PC-98: ROCKNIX's `pc-9800`, dArkOS's `pc98`.
    ("pc-9800-series", "pc-9800"),
    ("pc-9800-series", "pc98"),
];
/// RomM platforms that never go on the shelf, whatever folder matches them.
const NEVER: &[&str] = &["switch", "switch-2", "win", "win3x", "win9x", "windows-apps", "android", "ios"];

// ---- words --------------------------------------------------------------------------------------------------------

/// Why something didn't work, in words for the player (the English line is looked up in the language tables).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Failure {
    /// No answer: no network, the server is off, a wrong address.
    Unreachable,
    /// The program that talks to the server (curl) isn't on this system.
    NoTool,
    /// The network doesn't know the server's name.
    UnknownName,
    /// The server's certificate isn't one this device trusts: made at home, run out, or the clock is wrong.
    Untrusted,
    /// The address answered, but not as RomM does.
    NotRomm,
    /// 401: the token was revoked or has run out; pairing again helps.
    SignedOut,
    /// 403: the account may not do this.
    NoAccess,
    /// A pending upload has no verified account to return to.
    UnknownOwner,
    /// 404 for a game: RomM doesn't have it any more.
    Gone,
    /// The server has no device flow (older than 5.0): pair with a code.
    OldServer,
    /// The pairing code is wrong or ran out.
    BadCode,
    /// The approval was declined on the phone.
    Denied,
    /// The QR code's time ran out before it was approved.
    Expired,
    /// Not enough space: the bytes still needed.
    NoRoom(u64),
    /// The download stopped part way; the part stays and the next start goes on from there.
    Broke,
    /// B while it downloaded.
    Stopped,
    /// The file came out another size than RomM said.
    WrongSize,
    /// The card refused a write (read-only, a folder in the way).
    CantWrite,
    /// Any other error status from the server.
    Server(u16),
}

impl Failure {
    /// The line the player reads.
    pub fn words(&self) -> String {
        match self {
            // A handheld without Wi-Fi is never told to check it (tests/no_wifi_walk.rs): the line every network page says there.
            Failure::Unreachable => crate::device::wifi_or("Can't reach your RomM server. Check Wi-Fi and that the server is on.", crate::device::NEEDS_NETWORK).into(),
            Failure::NoTool => "This system has no secure download tool, so RomM can't connect.".into(),
            Failure::UnknownName => "That name wasn't found on your network. Try the server's IP address.".into(),
            Failure::Untrusted => "Your server's certificate isn't trusted here. Check the clock, or use a trusted certificate.".into(),
            Failure::NotRomm => "That address answers, but not as a RomM server. Check the address.".into(),
            Failure::SignedOut => "RomM doesn't accept this Pocket any more. Pair it again in Settings › Games › RomM.".into(),
            Failure::UnknownOwner => "Can't verify the account. Sync pending saves first, or sign out to keep them only here.".into(),
            Failure::NoAccess => "Your RomM account may not do this. Ask the server's owner for access.".into(),
            Failure::Gone => "RomM doesn't have this game any more. Refresh the list in Settings › Games › RomM.".into(),
            Failure::OldServer => "This RomM is older than 5.0 and can't pair by QR code. Choose Pair with a code.".into(),
            Failure::BadCode => "RomM didn't accept that code. Codes work once and for 5 minutes: make a new one.".into(),
            Failure::Denied => "The pairing was declined in RomM.".into(),
            Failure::Expired => "The code ran out before it was approved. Try again.".into(),
            Failure::NoRoom(need) => format!("Not enough free space: this game needs {} more.", crate::storage_space::size(*need)),
            Failure::Broke => "The download stopped. Start the game again to go on from where it stopped.".into(),
            Failure::Stopped => "Download stopped. Start the game again to go on from where it stopped.".into(),
            Failure::WrongSize => "The download came out the wrong size. Start the game again to fetch it anew.".into(),
            Failure::CantWrite => "The game can't be written to the card. Check that the card isn't full or locked.".into(),
            Failure::Server(code) => format!("RomM answered with an error ({code}). Try again later."),
        }
    }

    /// No answer came, whatever the reason: a later try may get one.
    pub fn no_answer(&self) -> bool {
        matches!(self, Failure::Unreachable | Failure::NoTool | Failure::UnknownName | Failure::Untrusted)
    }

    /// What an HTTP status means here (`None`: it worked). For an [`Answer`]: [`Answer::failure`], which knows more.
    pub fn of_status(status: u16) -> Option<Failure> {
        match status {
            200..=299 => None,
            0 => Some(Failure::Unreachable),
            401 => Some(Failure::SignedOut),
            403 => Some(Failure::NoAccess),
            404 => Some(Failure::Gone),
            code => Some(Failure::Server(code)),
        }
    }
}

// ---- the server's address -----------------------------------------------------------------------------------------

/// The address as typed ("192.0.2.10:8080", "romm.example.com", "https://games.home/romm/") as the origin the API is
/// under: a scheme (http when none was typed), no slash at the end, no `/api` or RomM page path. Err: the words why not.
pub fn normalize_server(typed: &str) -> Result<String, &'static str> {
    let t = typed.trim();
    if t.is_empty() {
        return Err("Type your RomM server's address.");
    }
    if t.chars().any(|c| c.is_whitespace() || c.is_control()) {
        return Err("An address has no spaces.");
    }
    let (scheme, rest) = match t.split_once("://") {
        Some((s, r)) if s.eq_ignore_ascii_case("http") || s.eq_ignore_ascii_case("https") => (s.to_ascii_lowercase(), r),
        Some(_) => return Err("The address starts with http:// or https://."),
        None => ("http".to_string(), t),
    };
    let rest = rest.split(['?', '#']).next().unwrap_or("");
    let (host, path) = rest.split_once('/').map_or((rest, ""), |(h, p)| (h, p));
    if host.is_empty() || host.contains('@') {
        return Err("Type the server's name or address, e.g. 192.0.2.10:8080.");
    }
    let name = host.rsplit_once(':').map_or(host, |(h, port)| if port.chars().all(|c| c.is_ascii_digit()) && !h.ends_with(':') && !h.is_empty() { h } else { host });
    let name_ok = (name.starts_with('[') && name.ends_with(']')) || name.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_'));
    if !name_ok {
        return Err("Type the server's name or address, e.g. 192.0.2.10:8080.");
    }
    let port = &host[name.len()..];
    let name = name.strip_suffix('.').unwrap_or(name);
    if name.is_empty() || name.ends_with('.') || port == ":" {
        return Err("Type the server's name or address, e.g. 192.0.2.10:8080.");
    }
    let host = match (scheme.as_str(), port) {
        ("http", ":80") | ("https", ":443") => name.to_owned(),
        _ => format!("{name}{port}"),
    };
    // A path RomM's own pages or the API live under is not part of the origin.
    let mut path = path.trim_end_matches('/').to_string();
    for tail in ["api", "pair/device", "login", "setup"] {
        if path == tail {
            path.clear();
        } else if let Some(p) = path.strip_suffix(&format!("/{tail}")) {
            path = p.to_string();
        }
    }
    Ok(if path.is_empty() { format!("{scheme}://{}", host.to_ascii_lowercase()) } else { format!("{scheme}://{}/{path}", host.to_ascii_lowercase()) })
}

/// The address without its scheme, for the screen ("192.0.2.10:8080").
pub fn shown_server(server: &str) -> &str {
    server.trim_start_matches("https://").trim_start_matches("http://")
}

/// One path segment of a URL: letters, digits and `-._~` as they are, everything else as `%XX`.
pub fn encode_segment(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'.' | b'_' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

// ---- the account --------------------------------------------------------------------------------------------------

/// The paired server, without the token (that is a file of its own).
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Account {
    /// The origin, as [`normalize_server`] gives it.
    pub server: String,
    /// Who RomM says this Pocket is signed in as.
    #[serde(default)]
    pub user: String,
    /// RomM's id of this Pocket (the device flow registers one).
    #[serde(default)]
    pub device_id: Option<String>,
    /// RomM lets this Pocket keep its saves there ([`SAVE_SCOPES`]): a pairing by QR code since 0.9. An older pairing,
    /// or one by code, only reads (`romm_saves`: "Pair again").
    #[serde(default)]
    pub saves: bool,
}

pub fn dir(data_dir: &Path) -> PathBuf {
    data_dir.join(DIR)
}

/// The paired account, if there is one with a token.
pub fn account(data_dir: &Path) -> Option<Account> {
    let text = crate::background_io::read_to_string(dir(data_dir).join(ACCOUNT_FILE)).ok()?;
    let a: Account = serde_json::from_str(&text).ok()?;
    (!a.server.is_empty() && token(data_dir).is_some()).then_some(a)
}

/// The token. Never printed, logged or put on a command line.
pub fn token(data_dir: &Path) -> Option<String> {
    crate::secret::load(&dir(data_dir).join(TOKEN_FILE)).filter(|t| t.chars().all(|c| c.is_ascii_graphic()))
}

/// Keeps a fresh pairing: the token readable by its owner only, then the account.
pub fn save_account(data_dir: &Path, account: &Account, token: &str) -> std::io::Result<()> {
    let d = dir(data_dir);
    std::fs::create_dir_all(&d)?;
    crate::secret::write_private(&d.join(TOKEN_FILE), token.as_bytes())?;
    // What the last pairing was allowed of the BIOS files counts no more.
    crate::romm_bios::forget(data_dir);
    let json = serde_json::to_vec_pretty(account).map_err(std::io::Error::other)?;
    crate::fsutil::write_atomic(&d.join(ACCOUNT_FILE), &json)
}

/// Unpairs: the token, the account and the list go; games already downloaded stay on the card, and so do half-finished
/// downloads' parts (removed with the rest of a system's hidden folder by [`forget_parts`]).
pub fn forget(data_dir: &Path) {
    forget_login(data_dir);
    crate::romm_saves::forget(data_dir);
}

/// Revoke the local login immediately. Only workers may wait for sync locks.
pub(crate) fn forget_login(data_dir: &Path) {
    let d = dir(data_dir);
    for f in [TOKEN_FILE, ACCOUNT_FILE, CATALOG_FILE] {
        let _ = std::fs::remove_file(d.join(f));
    }
    crate::romm_bios::forget(data_dir);
    clear_cache();
}

/// Removes the hidden download folders in `system_dirs` (what an unpaired server's broken-off downloads left).
pub fn forget_parts(system_dirs: &[PathBuf]) {
    for d in system_dirs {
        let parts = d.join(PARTS_DIR);
        if parts.is_dir() {
            let _ = std::fs::remove_dir_all(parts);
        }
    }
}

/// This Pocket's own id for RomM's device flow: random, made once, kept with the account.
pub fn device_identifier(data_dir: &Path) -> String {
    let path = dir(data_dir).join(DEVICE_ID_FILE);
    if let Some(id) = std::fs::read_to_string(&path).ok().map(|s| s.trim().to_string()).filter(|s| s.len() >= 16 && s.chars().all(|c| c.is_ascii_hexdigit())) {
        return id;
    }
    let mut bytes = [0u8; 16];
    if let Ok(mut f) = std::fs::File::open("/dev/urandom") {
        let _ = std::io::Read::read_exact(&mut f, &mut bytes);
    }
    if bytes == [0u8; 16] {
        let t = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_nanos());
        bytes = (t ^ (std::process::id() as u128) << 64).to_le_bytes();
    }
    let id: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
    let _ = std::fs::create_dir_all(dir(data_dir));
    let _ = crate::fsutil::write_atomic(&path, id.as_bytes());
    id
}

// ---- pairing ------------------------------------------------------------------------------------------------------

/// What the device flow's start gives: the code to show and the page to approve it at.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Pairing {
    pub device_code: String,
    /// "M9JXERPY": what the player sees and RomM's page asks for.
    pub user_code: String,
    /// The approval page with the code in it, for the QR code.
    pub url: String,
    /// Seconds between two questions.
    pub interval: u64,
    /// Seconds until the code runs out.
    pub expires_in: u64,
}

#[derive(Deserialize)]
struct InitReply {
    device_code: String,
    user_code: String,
    #[serde(default)]
    verification_path_complete: String,
    #[serde(default)]
    verification_path: String,
    #[serde(default)]
    interval: u64,
    #[serde(default)]
    expires_in: u64,
}

fn api(server: &str, path: &str) -> String {
    format!("{server}{path}")
}

/// The JSON body of an answer, or the failure its status means.
fn json_of<T: serde::de::DeserializeOwned>(a: &Answer) -> Result<T, Failure> {
    if let Some(f) = a.failure() {
        return Err(f);
    }
    serde_json::from_slice(&a.body).map_err(|_| Failure::NotRomm)
}

/// Starts RomM's device flow for this Pocket (`POST /api/auth/device/init`, open, no account needed).
pub fn device_init(net: &dyn Net, server: &str, identifier: &str, name: &str) -> Result<Pairing, Failure> {
    let body = serde_json::json!({
        "client_device_identifier": identifier,
        "name": name,
        "client": "pocket-ui",
        "platform": crate::romm_net::PLATFORM,
        "client_version": crate::romm_net::version(),
        "requested_scopes": SCOPES,
    })
    .to_string();
    let a = net.call("POST", &api(server, "/api/auth/device/init"), None, Some(&body));
    // No such route (RomM before 5.0), or a page that isn't the API (a web server's own 404 or 405).
    if matches!(a.status, 404 | 405) {
        return Err(if heartbeat(net, server).is_ok() { Failure::OldServer } else { Failure::NotRomm });
    }
    let r: InitReply = json_of(&a)?;
    let path = if r.verification_path_complete.is_empty() {
        format!("{}?user_code={}", if r.verification_path.is_empty() { "/pair/device" } else { &r.verification_path }, r.user_code)
    } else {
        r.verification_path_complete
    };
    if r.device_code.is_empty() || r.user_code.is_empty() || !path.starts_with('/') {
        return Err(Failure::NotRomm);
    }
    Ok(Pairing { device_code: r.device_code, user_code: r.user_code, url: format!("{server}{path}"), interval: r.interval.clamp(2, 30), expires_in: r.expires_in.clamp(30, 3600) })
}

/// What a question during the device flow found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Poll {
    /// Not approved yet: ask again after the interval.
    Waiting,
    /// Asked too often: wait longer.
    SlowDown,
    /// `saves`: RomM allowed what saves need ([`SAVE_SCOPES`]).
    Approved { token: String, device_id: Option<String>, saves: bool },
    Failed(Failure),
}

#[derive(Deserialize)]
struct TokenReply {
    access_token: String,
    #[serde(default)]
    device_id: Option<String>,
    /// What RomM approved (None: a server that doesn't say; it approved what was asked).
    #[serde(default)]
    scopes: Option<serde_json::Value>,
}

/// Whether the approved scopes (a list, or one space-separated string) hold every one of [`SAVE_SCOPES`].
fn allows_saves(scopes: Option<&serde_json::Value>) -> bool {
    let list: Vec<String> = match scopes {
        None | Some(serde_json::Value::Null) => return true,
        Some(serde_json::Value::Array(a)) => a.iter().filter_map(|v| v.as_str().map(str::to_string)).collect(),
        Some(serde_json::Value::String(s)) => s.split_whitespace().map(str::to_string).collect(),
        Some(_) => return false,
    };
    SAVE_SCOPES.iter().all(|w| list.iter().any(|s| s == w))
}

#[derive(Deserialize)]
struct Detail {
    #[serde(default)]
    detail: serde_json::Value,
}

/// Asks whether the player approved the code yet (`POST /api/auth/device/token`).
pub fn device_poll(net: &dyn Net, server: &str, device_code: &str) -> Poll {
    let body = serde_json::json!({ "device_code": device_code }).to_string();
    let a = net.call("POST", &api(server, "/api/auth/device/token"), None, Some(&body));
    if a.status == 200 {
        return match serde_json::from_slice::<TokenReply>(&a.body) {
            Ok(r) if valid_token(&r.access_token) => {
                let saves = allows_saves(r.scopes.as_ref());
                Poll::Approved { token: r.access_token, device_id: r.device_id, saves }
            }
            _ => Poll::Failed(Failure::NotRomm),
        };
    }
    if a.status == 0 {
        // The network went for a moment: the next question may get through.
        return Poll::Waiting;
    }
    let detail = serde_json::from_slice::<Detail>(&a.body).ok().and_then(|d| d.detail.as_str().map(str::to_string)).unwrap_or_default();
    match detail.as_str() {
        "authorization_pending" => Poll::Waiting,
        "slow_down" => Poll::SlowDown,
        "access_denied" => Poll::Failed(Failure::Denied),
        "expired_token" => Poll::Failed(Failure::Expired),
        _ if a.status == 429 => Poll::SlowDown,
        _ => Poll::Failed(a.failure().unwrap_or(Failure::NotRomm)),
    }
}

#[derive(Deserialize)]
struct ExchangeReply {
    raw_token: String,
    #[serde(default)]
    device_id: Option<String>,
}

/// The 8 digits of a Client API Token's pairing (RomM 4.8 and newer: Client API Tokens → Pair) for its token.
pub fn exchange_code(net: &dyn Net, server: &str, code: &str) -> Result<(String, Option<String>), Failure> {
    let code: String = code.chars().filter(|c| c.is_ascii_alphanumeric()).collect();
    if code.len() < 6 {
        return Err(Failure::BadCode);
    }
    let body = serde_json::json!({ "code": code }).to_string();
    let a = net.call("POST", &api(server, "/api/client-tokens/exchange"), None, Some(&body));
    match a.status {
        200 => match serde_json::from_slice::<ExchangeReply>(&a.body) {
            Ok(r) if valid_token(&r.raw_token) => Ok((r.raw_token, r.device_id)),
            _ => Err(Failure::NotRomm),
        },
        400 | 401 | 404 | 410 | 422 => Err(if heartbeat(net, server).is_ok() { Failure::BadCode } else { Failure::NotRomm }),
        _ => Err(a.failure().unwrap_or(Failure::NotRomm)),
    }
}

/// A token as RomM makes them: printable, no spaces, not absurdly long.
fn valid_token(t: &str) -> bool {
    (16..=4096).contains(&t.len()) && t.chars().all(|c| c.is_ascii_graphic())
}

#[derive(Deserialize)]
struct Heartbeat {
    #[serde(rename = "SYSTEM")]
    system: HeartbeatSystem,
}

#[derive(Deserialize)]
struct HeartbeatSystem {
    #[serde(rename = "VERSION", default)]
    version: String,
}

/// RomM's version, which also proves the address is a RomM server (`GET /api/heartbeat`, open).
pub fn heartbeat(net: &dyn Net, server: &str) -> Result<String, Failure> {
    let a = net.call("GET", &api(server, "/api/heartbeat"), None, None);
    if a.status == 0 {
        return Err(a.failure().unwrap_or(Failure::Unreachable));
    }
    if a.status != 200 {
        return Err(Failure::NotRomm);
    }
    serde_json::from_slice::<Heartbeat>(&a.body).map(|h| h.system.version).map_err(|_| Failure::NotRomm)
}

#[derive(Deserialize)]
struct Me {
    #[serde(default)]
    username: String,
}

/// Who the token belongs to (`GET /api/users/me`); a token that no longer works says so here.
pub fn whoami(net: &dyn Net, server: &str, token: &str) -> Result<String, Failure> {
    let a = net.call("GET", &api(server, "/api/users/me"), Some(token), None);
    json_of::<Me>(&a).map(|m| m.username)
}

// ---- the list -----------------------------------------------------------------------------------------------------

/// One file of a game that is a folder on the server (a disc's sheet and tracks).
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Part {
    /// RomM's id of the file (`file_ids` of the download).
    #[serde(default)]
    pub id: u64,
    pub name: String,
    pub size: u64,
}

/// A game of the server this Pocket can play.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// RomM's id of the game.
    pub id: u64,
    /// Our system's id ("gba").
    pub system: String,
    /// Its file's name on the server, or its folder's for a game of several files.
    pub file: String,
    /// The name RomM shows.
    pub name: String,
    /// Bytes in all.
    pub size: u64,
    /// A game of several files: those files (all in its folder), and the one that starts it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub parts: Vec<Part>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub launch: Option<String>,
    /// The cover's path on the server (`/assets/romm/resources/…`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover: Option<String>,
    /// The cover's address outside the server (RomM's `url_cover`) when the server has none of its own: https only
    /// ([`outside_cover`]), and fetched without the token.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub cover_url: Option<String>,
    /// RomM's description of the game.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
}

impl Entry {
    /// Where the game is once it is downloaded, in its system's folder `dir`: the file, or the start file in its folder.
    pub fn path_in(&self, dir: &Path) -> PathBuf {
        match &self.launch {
            Some(start) => dir.join(&self.file).join(start),
            None => dir.join(&self.file),
        }
    }

    /// The name of the file the shelf shows: the file, or the start file of a game of several files.
    fn shelf_name(&self) -> &str {
        self.launch.as_deref().unwrap_or(&self.file)
    }

    /// The game `path` is, by its names (system folder or not): `<file>`, or `<file>/<launch>`.
    fn is_at(&self, path: &Path) -> bool {
        let name = path.file_name().and_then(|n| n.to_str());
        match &self.launch {
            None => name == Some(self.file.as_str()),
            Some(start) => name == Some(start.as_str()) && path.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()) == Some(self.file.as_str()),
        }
    }

    /// Case-insensitive [`Self::is_at`] for FAT32/exFAT cards where a ROM on disk differs only in letter case.
    fn is_at_ci(&self, path: &Path) -> bool {
        let name = path.file_name().and_then(|n| n.to_str());
        match &self.launch {
            None => name.is_some_and(|n| n.eq_ignore_ascii_case(&self.file)),
            Some(start) => {
                name.is_some_and(|n| n.eq_ignore_ascii_case(start))
                    && path.parent().and_then(|p| p.file_name()).and_then(|n| n.to_str()).is_some_and(|f| f.eq_ignore_ascii_case(&self.file))
            }
        }
    }
}

/// The server's games this Pocket can play, as the last refresh found them.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Catalog {
    pub server: String,
    /// When it was read (seconds since 1970).
    pub fetched: u64,
    pub games: Vec<Entry>,
    /// Games of platforms this Pocket has no system for, or files it can't start: counted, not listed.
    #[serde(default)]
    pub skipped: usize,
    /// The server had more than [`MAX_GAMES`].
    #[serde(default)]
    pub cut: bool,
    /// Read while a part of this Pocket's system list was damaged, and no whole list of the server came before it: which
    /// games are RomM's is not known from it ([`Catalog::keep_from`]).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub incomplete: bool,
    /// RomM's MD5 of each file of a game (by file name), by game id: save sync takes a game on the card for RomM's only
    /// when its files are RomM's (`romm_saves::is_romms_file`). Lists read before 0.9 have none.
    #[serde(default, skip_serializing_if = "std::collections::HashMap::is_empty")]
    pub md5s: HashMap<u64, Vec<(String, String)>>,
    /// [`Catalog::find`]'s index, built on the first look-up; never saved, never compared, a clone starts without one.
    #[serde(skip)]
    pub index: FindIndex,
}

/// [`Catalog::find`]'s index: each game's file name on the shelf (its start file for a game of several files) → the
/// places of the games with that name, in list order. A shelf of 1,500 RomM games against a list of 12,000 asked once
/// per game was 18 million comparisons; by name it is one look-up each. Built from the list as it is at the first
/// look-up: a list that grew or shrank since then is searched in full instead.
#[derive(Default)]
pub struct FindIndex(std::sync::OnceLock<(usize, HashMap<String, Vec<usize>>)>);

impl Clone for FindIndex {
    fn clone(&self) -> Self {
        FindIndex::default()
    }
}

impl PartialEq for FindIndex {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

impl std::fmt::Debug for FindIndex {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("FindIndex")
    }
}

impl Catalog {
    /// For a list that was read while a part of this Pocket's system list was damaged: the games of the damaged systems are
    /// missing in it, or stand in another system that takes their files. Every game of `old`, the list before it, stays as
    /// it is there until a list is read with every system; this one only adds what is new. Without an `old` list to go by,
    /// it is [`Catalog::incomplete`].
    pub fn keep_from(&mut self, old: Option<&Catalog>) {
        let old = old.filter(|o| o.server == self.server);
        self.incomplete = (self.skipped > 0 || !self.games.is_empty()) && old.is_none_or(|o| o.incomplete);
        if let Some(old) = old {
            self.put_first(old.games.iter().collect(), &old.md5s);
        }
    }

    /// For a list that was read with an undamaged system list: a system that `old`, the list before it, has games of may
    /// be gone from `systems` as a whole, which looks like any other list without it. What the server has for it was only
    /// counted then, so its games stay as they are in `old` until a list is read with that system again. Every other
    /// system's games are the server's: one that was deleted there goes.
    pub fn keep_absent(&mut self, old: Option<&Catalog>, systems: &[crate::library::SysInfo]) {
        let Some(old) = old.filter(|o| o.server == self.server) else { return };
        let absent: Vec<&Entry> = old.games.iter().filter(|e| !systems.iter().any(|s| s.id == e.system)).collect();
        if absent.is_empty() {
            return;
        }
        // Where `old` doesn't say everything, it doesn't of these systems either.
        self.incomplete = old.incomplete;
        self.put_first(absent, &old.md5s);
    }

    /// `kept`, games of the list before this one, stand in it as they were there; of its own games only the others stay.
    fn put_first(&mut self, kept: Vec<&Entry>, md5s: &HashMap<u64, Vec<(String, String)>>) {
        let ids: std::collections::HashSet<u64> = kept.iter().map(|e| e.id).collect();
        let files: std::collections::HashSet<(&str, String)> = kept.iter().map(|e| (e.system.as_str(), e.file.to_lowercase())).collect();
        let new = std::mem::take(&mut self.games).into_iter().filter(|e| !ids.contains(&e.id) && !files.contains(&(e.system.as_str(), e.file.to_lowercase())));
        self.games = kept.iter().map(|e| (*e).clone()).chain(new).collect();
        self.md5s.retain(|id, _| !ids.contains(id));
        self.md5s.extend(md5s.iter().filter(|(id, _)| ids.contains(id)).map(|(id, md5s)| (*id, md5s.clone())));
        self.index = FindIndex::default();
    }

    /// The game of `system` at `path` (the shelf's path of a RomM game, before or after its download): the first one in
    /// the list, by name through [`FindIndex`]. Prefers an exact filename match and falls back to case-insensitive
    /// matching so FAT32/exFAT cards still sync when a file differs only in letter case; that fallback names a game
    /// only when exactly one game matches, never one of several whose names differ only in letter case.
    pub fn find(&self, system: &str, path: &Path) -> Option<&Entry> {
        let (len, by_name) = self.index.0.get_or_init(|| {
            let mut by_name: HashMap<String, Vec<usize>> = HashMap::new();
            for (i, e) in self.games.iter().enumerate() {
                by_name.entry(e.shelf_name().to_ascii_lowercase()).or_default().push(i);
            }
            (self.games.len(), by_name)
        });
        if *len != self.games.len() {
            return Self::pick(self.games.iter(), system, path);
        }
        let name = path.file_name()?.to_str()?.to_ascii_lowercase();
        let hits = by_name.get(&name)?;
        Self::pick(hits.iter().filter_map(|&i| self.games.get(i)), system, path)
    }

    /// The exact match among `games` first; else the one case-insensitive match, None when there are several.
    fn pick<'a>(games: impl Iterator<Item = &'a Entry> + Clone, system: &str, path: &Path) -> Option<&'a Entry> {
        if let Some(e) = games.clone().find(|e| e.system == system && e.is_at(path)) {
            return Some(e);
        }
        let mut ci = games.filter(|e| e.system == system && e.is_at_ci(path));
        let one = ci.next()?;
        ci.next().is_none().then_some(one)
    }

    /// Games per system, for the page ("12 games in 3 systems").
    pub fn systems(&self) -> usize {
        let mut s: Vec<&str> = self.games.iter().map(|e| e.system.as_str()).collect();
        s.sort_unstable();
        s.dedup();
        s.len()
    }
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
    #[serde(default)]
    rom_count: u64,
}

#[derive(Deserialize)]
struct RomPage {
    #[serde(default)]
    items: Vec<RomJson>,
    #[serde(default)]
    total: Option<u64>,
}

#[derive(Deserialize)]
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
    path_cover_large: Option<String>,
    #[serde(default)]
    path_cover_small: Option<String>,
    /// The cover's address at RomM's metadata source, for a game the server keeps no cover of its own for.
    #[serde(default)]
    url_cover: Option<String>,
    #[serde(default)]
    summary: Option<String>,
    #[serde(default)]
    files: Vec<FileJson>,
}

#[derive(Deserialize)]
struct FileJson {
    #[serde(default)]
    id: u64,
    #[serde(default)]
    file_name: String,
    #[serde(default)]
    file_path: String,
    #[serde(default)]
    file_size_bytes: u64,
    #[serde(default)]
    md5_hash: Option<String>,
}

/// Our system for a RomM platform, among the systems of this Pocket (`library::all_systems`).
pub fn system_for(slug: &str, fs_slug: &str, name: &str, systems: &[crate::library::SysInfo]) -> Option<String> {
    if NEVER.contains(&slug) || NEVER.contains(&fs_slug) {
        return None;
    }
    for (_, id) in EXTRA_SLUGS.iter().filter(|(s, _)| *s == slug || *s == fs_slug) {
        if let Some(s) = systems.iter().find(|s| s.id == *id) {
            return Some(s.id.clone());
        }
    }
    [fs_slug, slug, name].iter().filter(|n| !n.is_empty()).find_map(|n| crate::library::system_for_folder(n, systems)).map(|s| s.id.clone())
}

/// The file of a game of several files that starts it: a playlist, then a disc sheet, then a disc image, then the first
/// file the system takes.
fn start_file(parts: &[Part], exts: &[String]) -> Option<String> {
    let ext = |p: &Part| p.name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase()).unwrap_or_default();
    for want in ["m3u", "cue", "gdi", "ccd", "chd", "iso", "cdi", "pbp"] {
        if let Some(p) = parts.iter().find(|p| ext(p) == want && exts.iter().any(|e| e == want)) {
            return Some(p.name.clone());
        }
    }
    parts.iter().find(|p| exts.contains(&ext(p))).map(|p| p.name.clone())
}

/// A file name that is safe to make on the card: no folders, nothing hidden, nothing a FAT card refuses.
fn plain_name(n: &str) -> bool {
    !n.is_empty() && n.len() <= 255 && !n.starts_with('.') && !n.contains(['/', '\\', '\0', ':', '*', '?', '"', '<', '>', '|']) && n.trim() == n
}

/// One RomM game as a list entry, if this Pocket can start it.
fn entry_of(r: RomJson, system: &crate::library::SysInfo) -> Option<Entry> {
    if r.missing_from_fs || !plain_name(&r.fs_name) {
        return None;
    }
    let mut exts = system.extensions.clone();
    exts.extend(crate::hostsys::shelf_extensions(&system.id).iter().map(|e| e.to_string()));
    let name = r.name.filter(|n| !n.trim().is_empty()).unwrap_or_else(|| crate::library::display_name(r.fs_name.rsplit_once('.').map_or(r.fs_name.as_str(), |(s, _)| s)));
    let cover = r.path_cover_large.or(r.path_cover_small).map(|c| c.split('?').next().unwrap_or_default().to_string()).filter(|c| c.starts_with('/'));
    let cover_url = r.url_cover.filter(|_| cover.is_none()).and_then(|u| outside_cover(&u).map(str::to_string));
    let summary = r.summary.filter(|s| !s.trim().is_empty());
    if !r.has_multiple_files {
        let ext = r.fs_name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase())?;
        if !exts.contains(&ext) {
            return None;
        }
        return Some(Entry { id: r.id, system: system.id.clone(), file: r.fs_name, name, size: r.fs_size_bytes, parts: Vec::new(), launch: None, cover, cover_url, summary });
    }
    // A folder: every file directly in it (a game with folders inside stays on the server for now).
    let folder = r.fs_name.clone();
    let mut parts = Vec::new();
    for f in r.files {
        let inside = f.file_path.trim_end_matches('/').rsplit('/').next() == Some(folder.as_str());
        if !inside || !plain_name(&f.file_name) {
            return None;
        }
        parts.push(Part { id: f.id, name: f.file_name, size: f.file_size_bytes });
    }
    let launch = start_file(&parts, &exts)?;
    let size = parts.iter().map(|p| p.size).sum();
    Some(Entry { id: r.id, system: system.id.clone(), file: folder, name, size, parts, launch: Some(launch), cover, cover_url, summary })
}

/// RomM's MD5 of each file of a game (by file name), as the list keeps them ([`Catalog::md5s`]).
fn md5s_of(files: &[FileJson]) -> Vec<(String, String)> {
    files.iter().filter_map(|f| f.md5_hash.clone().filter(|h| h.len() == 32 && h.bytes().all(|b| b.is_ascii_hexdigit())).map(|h| (f.file_name.clone(), h.to_ascii_lowercase()))).collect()
}

/// One game as `GET /api/roms/{id}` answers it, for a game the list doesn't have yet (`romm_installs`): the list entry
/// for `system` with RomM's MD5s of its files, as [`fetch_catalog`] would keep them. None: this Pocket can't start it.
pub(crate) fn entry_from_json(body: &[u8], system: &crate::library::SysInfo) -> Option<(Entry, Vec<(String, String)>)> {
    let r: RomJson = serde_json::from_slice(body).ok()?;
    let md5s = md5s_of(&r.files);
    entry_of(r, system).map(|e| (e, md5s))
}

fn now_secs() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

/// Reads the server's list (`GET /api/platforms`, then `GET /api/roms` page by page for each platform we have a system
/// for). `stop`: give up between two pages.
pub fn fetch_catalog(net: &dyn Net, server: &str, token: &str, systems: &[crate::library::SysInfo], stop: &AtomicBool) -> Result<Catalog, Failure> {
    let a = net.call("GET", &api(server, "/api/platforms"), Some(token), None);
    let platforms: Vec<PlatformJson> = json_of(&a)?;
    let mut cat = Catalog { server: server.to_string(), fetched: now_secs(), ..Catalog::default() };
    for p in platforms.iter().filter(|p| p.rom_count > 0) {
        let Some(id) = system_for(&p.slug, &p.fs_slug, &p.name, systems) else {
            cat.skipped += p.rom_count as usize;
            continue;
        };
        let Some(sys) = systems.iter().find(|s| s.id == id) else { continue };
        let mut offset = 0usize;
        loop {
            if stop.load(Ordering::Relaxed) {
                return Err(Failure::Stopped);
            }
            let url = api(server, &format!("/api/roms?platform_ids={}&limit={PAGE}&offset={offset}&order_by=name&order_dir=asc&with_files=true&with_char_index=false&with_filter_values=false", p.id));
            let page: RomPage = json_of(&net.call("GET", &url, Some(token), None))?;
            let n = page.items.len();
            for r in page.items {
                // The MD5 of the file that starts the game (the only file, or the start file of a folder).
                let md5s = md5s_of(&r.files);
                match entry_of(r, sys) {
                    Some(e) if cat.games.len() < MAX_GAMES => {
                        if !md5s.is_empty() {
                            cat.md5s.insert(e.id, md5s);
                        }
                        cat.games.push(e)
                    }
                    Some(_) => cat.cut = true,
                    None => cat.skipped += 1,
                }
            }
            offset += n;
            if n == 0 || n < PAGE || page.total.is_some_and(|t| offset as u64 >= t) || cat.cut {
                break;
            }
        }
    }
    // Two RomM games with the same file in one system (two platforms that are one system here): the first is kept.
    let mut seen = std::collections::HashSet::new();
    let before = cat.games.len();
    cat.games.retain(|e| seen.insert((e.system.clone(), e.file.to_lowercase())));
    cat.skipped += before - cat.games.len();
    Ok(cat)
}

pub fn save_catalog(data_dir: &Path, cat: &Catalog) -> std::io::Result<()> {
    let json = serde_json::to_vec(cat).map_err(std::io::Error::other)?;
    crate::fsutil::write_atomic(&dir(data_dir).join(CATALOG_FILE), &json)?;
    clear_cache();
    Ok(())
}

/// The list as the last refresh kept it, for the account that is paired now (a list of another server is no list).
pub fn load_catalog(data_dir: &Path) -> Option<Catalog> {
    read_catalog(data_dir, &account(data_dir)?).ok().flatten()
}

/// The list kept for `account`, telling one that is there but can't be read (`Err`) from none kept for this pairing yet.
/// The pairing is the caller's: read here once more, one that fails this time would pass for "no list".
pub fn read_catalog(data_dir: &Path, account: &Account) -> Result<Option<Catalog>, String> {
    let text = match crate::background_io::read(dir(data_dir).join(CATALOG_FILE)) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("{CATALOG_FILE}: {e}")),
    };
    let mut cat: Catalog = serde_json::from_slice(&text).map_err(|e| format!("{CATALOG_FILE}: {e}"))?;
    // The same server typed another way (`https://h:443`) is the same one: its list goes by the pairing's address.
    let same = cat.server == account.server || normalize_server(&cat.server).is_ok_and(|a| normalize_server(&account.server).is_ok_and(|b| a == b));
    if same {
        cat.server.clone_from(&account.server);
    }
    Ok(same.then_some(cat))
}

// ---- the shelf ----------------------------------------------------------------------------------------------------

type Cached = Option<(PathBuf, Option<std::time::SystemTime>, Arc<Catalog>)>;
static CACHE: Mutex<Cached> = Mutex::new(None);

fn clear_cache() {
    *CACHE.lock().unwrap_or_else(|e| e.into_inner()) = None;
}

/// The list for the shelf, read once per change of its file (the library's scan asks once per system).
pub fn shelf_catalog(data_dir: &Path) -> Option<Arc<Catalog>> {
    let file = dir(data_dir).join(CATALOG_FILE);
    let stamp = crate::background_io::metadata(&file).and_then(|m| m.modified()).ok();
    stamp?;
    let mut cache = CACHE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((d, s, cat)) = cache.as_ref() {
        if d == data_dir && *s == stamp {
            return Some(cat.clone());
        }
    }
    let cat = Arc::new(load_catalog(data_dir)?);
    *cache = Some((data_dir.to_path_buf(), stamp, cat.clone()));
    Some(cat)
}

/// The server's games of `system` (whose folder is `dir`) that aren't among `local` (by file name, any case): each at the
/// path its download will have. Their names are RomM's. None while Show games is Downloaded ([`not_on_card`] has them).
pub fn shelf_games(data_dir: &Path, system: &str, dir: &Path, local: &[crate::library::Game]) -> Vec<crate::library::Game> {
    // Settings → Games → RomM → Show games: Downloaded only.
    if crate::romm_shelf::Prefs::load(data_dir).games_downloaded_only() {
        return Vec::new();
    }
    not_on_card(data_dir, system, dir, local)
}

/// The server's games of `system` that aren't among `local`, whatever Show games says: the shelf's with All, Search's
/// "All RomM" with Downloaded (`romm_shelf::off_shelf`).
pub fn not_on_card(data_dir: &Path, system: &str, dir: &Path, local: &[crate::library::Game]) -> Vec<crate::library::Game> {
    // The dArkOS port shows the games folders read only: a RomM game could never download there (`darkos::LEAVES_OUT`).
    if crate::device::darkos_port() {
        return Vec::new();
    }
    let Some(cat) = shelf_catalog(data_dir) else { return Vec::new() };
    let have: std::collections::HashSet<String> = local.iter().filter_map(|g| g.path.file_name()?.to_str().map(str::to_lowercase)).collect();
    let folders: std::collections::HashSet<String> = local.iter().filter_map(|g| g.path.parent()?.file_name()?.to_str().map(str::to_lowercase)).collect();
    cat.games
        .iter()
        .filter(|e| e.system == system)
        .filter(|e| match &e.launch {
            None => !have.contains(&e.file.to_lowercase()),
            Some(_) => !folders.contains(&e.file.to_lowercase()) && !crate::background_io::exists(dir.join(&e.file)),
        })
        .map(|e| crate::library::Game { name: e.name.clone(), path: e.path_in(dir) })
        .collect()
}

/// RomM's names of the games of `system` by file name (lower case; a game in a folder by its start file), so a game on the
/// card that came from RomM keeps RomM's name and nothing on the shelf changes when its download lands.
pub fn names_in(data_dir: &Path, system: &str) -> HashMap<String, String> {
    let Some(cat) = shelf_catalog(data_dir) else { return HashMap::new() };
    cat.games.iter().filter(|e| e.system == system).map(|e| (e.launch.as_deref().unwrap_or(&e.file).to_lowercase(), e.name.clone())).collect()
}

// ---- downloads ----------------------------------------------------------------------------------------------------

/// A download's progress and its stop, shared between the worker and the screen.
#[derive(Debug, Default)]
pub struct Progress {
    pub done: AtomicU64,
    pub total: AtomicU64,
    pub stop: AtomicBool,
}

impl Progress {
    pub fn fraction(&self) -> f32 {
        let total = self.total.load(Ordering::Relaxed);
        if total == 0 {
            return 0.0;
        }
        (self.done.load(Ordering::Relaxed) as f64 / total as f64).clamp(0.0, 1.0) as f32
    }
}

/// How a transfer of one file ended (`Net::fetch`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fetched {
    /// The whole file is in the part.
    Done,
    /// An HTTP status other than 200/206 (no bytes were written for it).
    Status(u16),
    /// No answer at all.
    Unreachable,
    /// No answer at all, for a reason with words of its own ([`Fetched::without`]).
    Unanswered(Failure),
    /// The connection broke part way.
    Broke,
    /// The card refused the write (full).
    NoSpace,
    /// The card refused the write (other).
    CantWrite,
    Stopped,
}

impl Fetched {
    /// No answer, and why.
    pub fn without(why: Failure) -> Fetched {
        if why == Failure::Unreachable { Fetched::Unreachable } else { Fetched::Unanswered(why) }
    }
}

/// Held while a download writes its parts ([`download_installed`]).
static DOWNLOADING: Mutex<()> = Mutex::new(());

/// Downloads `entry` to `dest` (its path on the shelf, [`Entry::path_in`]), unless it is there already. The parts grow in
/// `<system folder>/.pocket-ui-romm/`, and the next try goes on from the bytes a broken-off one left.
pub fn download(net: &dyn Net, server: &str, token: &str, entry: &Entry, dest: &Path, progress: &Progress) -> Result<(), Failure> {
    download_installed(net, server, token, entry, &[], dest, progress).map(|_| ())
}

/// What a part was begun for: the server, the game and the file, its size and RomM's MD5 of it (`md5`, from the list).
/// A part begun for anything else (RomM replaced the game under the same id and name, another server) is never
/// continued: its bytes and the new ones would make a file that is neither.
fn part_stamp(server: &str, entry: &Entry, name: &str, size: u64, file_id: u64, md5: Option<&str>) -> String {
    format!(
        "pocket-ui part 1\nserver {}\nrom {}\nfile {file_id} {name}\nsize {size}\nmd5 {}\n",
        server.trim_end_matches('/'),
        entry.id,
        md5.map_or("-".to_string(), str::to_ascii_lowercase)
    )
}

/// The file beside a part that says what it was begun for ([`part_stamp`]).
fn stamp_path(parts_dir: &Path, name: &str) -> PathBuf {
    parts_dir.join(format!("{name}.part.for"))
}

/// [`download`], saying whether this call put RomM's game in place (true) or found a game there already, before or after
/// the transfer (false: a file that appeared meanwhile is never replaced, and is no proof of RomM's game). `md5s` are
/// RomM's MD5s of the game's files by name, as the list has them: a part is only continued for the same ones.
pub fn download_installed(net: &dyn Net, server: &str, token: &str, entry: &Entry, md5s: &[(String, String)], dest: &Path, progress: &Progress) -> Result<bool, Failure> {
    // One download at a time: a start's download and an install from RomM's web page (`romm_installs`) of the same game
    // would append to the same part. The other one waits until this one ended (a start stops an install first).
    let _one = DOWNLOADING.lock().unwrap_or_else(|e| e.into_inner());
    // `dest` is the start file; the thing renamed into place is the game's file, or its folder.
    let target = if entry.launch.is_some() { dest.parent().map(Path::to_path_buf).ok_or(Failure::CantWrite)? } else { dest.to_path_buf() };
    if dest.exists() {
        return Ok(false);
    }
    let system_dir = target.parent().ok_or(Failure::CantWrite)?;
    let parts_dir = system_dir.join(PARTS_DIR).join(entry.id.to_string());
    std::fs::create_dir_all(&parts_dir).map_err(|_| Failure::CantWrite)?;
    let files: Vec<(String, u64, u64)> = if entry.parts.is_empty() { vec![(entry.file.clone(), entry.size, 0)] } else { entry.parts.iter().map(|p| (p.name.clone(), p.size, p.id)).collect() };
    // A part left from another revision of the game (or another server) starts over, before anything is counted.
    for (name, size, file_id) in &files {
        let md5 = md5s.iter().find(|(n, _)| n == name).map(|(_, m)| m.as_str());
        let stamp = part_stamp(server, entry, name, *size, *file_id, md5);
        let at = stamp_path(&parts_dir, name);
        if std::fs::read_to_string(&at).ok().as_deref() != Some(stamp.as_str()) {
            let part = parts_dir.join(format!("{name}.part"));
            match std::fs::remove_file(&part) {
                Ok(()) => {}
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(_) => return Err(Failure::CantWrite),
            }
            crate::fsutil::write_atomic(&at, stamp.as_bytes()).map_err(|_| Failure::CantWrite)?;
        }
    }
    let have = |name: &str| std::fs::metadata(parts_dir.join(format!("{name}.part"))).map_or(0, |m| m.len());
    let total: u64 = files.iter().map(|(_, s, _)| s).sum();
    let already: u64 = files.iter().map(|(n, s, _)| have(n).min(*s)).sum();
    progress.total.store(total, Ordering::Relaxed);
    progress.done.store(already, Ordering::Relaxed);
    let need = total.saturating_sub(already) + RESERVE;
    if let Some((free, _)) = crate::storage_space::free_space(&parts_dir) {
        if free < need {
            return Err(Failure::NoRoom(need - free));
        }
    }
    let mut before = 0u64;
    for (name, size, file_id) in &files {
        let part = parts_dir.join(format!("{name}.part"));
        if have(name) > *size {
            let _ = std::fs::remove_file(&part);
        }
        if have(name) != *size || *size == 0 {
            let url = match &entry.launch {
                None => api(server, &format!("/api/roms/{}/content/{}", entry.id, encode_segment(name))),
                // One file of a game in a folder, as it is (the whole folder would come as a zip).
                Some(_) => api(server, &format!("/api/roms/{}/content/{}?file_ids={file_id}", entry.id, encode_segment(name))),
            };
            let base = before;
            let watch = |n: u64| progress.done.store(base + n, Ordering::Relaxed);
            let result = net.fetch(&url, token, &part, *size, &progress.stop, &watch);
            match result {
                Fetched::Done => {}
                Fetched::Status(416) if have(name) == *size => {}
                Fetched::Status(404) => return Err(Failure::Gone),
                Fetched::Status(s) => {
                    // A status's body never lands in the part, but a server that ignored the range may have.
                    return Err(Failure::of_status(s).unwrap_or(Failure::Broke));
                }
                Fetched::Unreachable => return Err(Failure::Unreachable),
                Fetched::Unanswered(why) => return Err(why),
                Fetched::Broke => return Err(Failure::Broke),
                Fetched::Stopped => return Err(Failure::Stopped),
                Fetched::NoSpace => {
                    let _ = std::fs::remove_file(&part);
                    return Err(Failure::NoRoom(size.saturating_sub(have(name)) + RESERVE));
                }
                Fetched::CantWrite => return Err(Failure::CantWrite),
            }
            if have(name) != *size {
                let _ = std::fs::remove_file(&part);
                return Err(Failure::WrongSize);
            }
        }
        before += size;
        progress.done.store(before, Ordering::Relaxed);
    }
    // All there: into place, never over a file that is there now.
    if target.exists() {
        return Ok(false);
    }
    // The stamps stay out of the game's place (a game in a folder takes the whole folder).
    for (name, _, _) in &files {
        let _ = std::fs::remove_file(stamp_path(&parts_dir, name));
    }
    if entry.launch.is_none() {
        let part = parts_dir.join(format!("{}.part", entry.file));
        hard_rename(&part, &target)?;
    } else {
        for (name, _, _) in &files {
            let part = parts_dir.join(format!("{name}.part"));
            let into = parts_dir.join(name);
            std::fs::rename(&part, &into).map_err(|_| Failure::CantWrite)?;
        }
        hard_rename(&parts_dir, &target)?;
    }
    let _ = std::fs::remove_dir(&parts_dir);
    let _ = std::fs::remove_dir(system_dir.join(PARTS_DIR));
    Ok(true)
}

/// Renames `from` to `to` only when nothing is at `to` (a file that appeared meanwhile is never replaced).
fn hard_rename(from: &Path, to: &Path) -> Result<(), Failure> {
    if to.symlink_metadata().is_ok() {
        return Err(Failure::CantWrite);
    }
    std::fs::rename(from, to).map_err(|_| Failure::CantWrite)
}

// ---- covers -------------------------------------------------------------------------------------------------------

/// The most a cover may be as it comes. Anything bigger is cut off by the transfer and then refused as a broken picture.
pub const MAX_COVER: u64 = 8 << 20;

/// RomM's cover of `entry` into the cover cache (`covers::cover_path`, PNG) when it has one and there is none yet. A
/// JPEG is turned into a PNG; any other picture is left (the box art download finds one by name then). True when one was
/// written.
///
/// From the server's own copy (`path_cover_large`, with the token), else from the address RomM's metadata source gave
/// (`url_cover`: https only, never with the token). The file is cut off at [`MAX_COVER`], decoded whole as the shelf
/// would read it (a broken or cut-off picture is never kept) and put in place with one rename, never over a cover that
/// is there by then.
pub fn fetch_cover(net: &dyn Net, server: &str, token: &str, data_dir: &Path, entry: &Entry, shelf_path: &Path) -> bool {
    cover_into(net, server, token, data_dir, entry, shelf_path) == Cover::Got
}

/// How [`cover_into`] ended.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Cover {
    Got,
    /// No cover to ask for, one there already, or one that isn't a picture we can show.
    Not,
    /// The server didn't answer, or doesn't accept the token any more: asking it for more covers now is no use.
    Unreachable,
}

fn cover_into(net: &dyn Net, server: &str, token: &str, data_dir: &Path, entry: &Entry, shelf_path: &Path) -> Cover {
    let dest = crate::covers::cover_path(data_dir, &entry.system, shelf_path);
    if dest.exists() {
        return Cover::Not;
    }
    // The token goes only to the paired server: an address elsewhere is asked without it.
    let (url, auth) = match (&entry.cover, &entry.cover_url) {
        (Some(cover), _) => match server_path(cover) {
            Some(path) => (api(server, &path), token),
            None => return Cover::Not,
        },
        (None, Some(outside)) => match outside_cover(outside) {
            Some(url) => (url.to_string(), ""),
            None => return Cover::Not,
        },
        (None, None) => return Cover::Not,
    };
    // Through a file, as a game is: the same on every platform, and a picture is bytes, not text.
    let Some(dir) = dest.parent() else { return Cover::Not };
    if std::fs::create_dir_all(dir).is_err() {
        return Cover::Not;
    }
    let tmp = dir.join(format!(".romm-{}.part", entry.id));
    let _ = std::fs::remove_file(&tmp);
    let got = net.fetch(&url, auth, &tmp, MAX_COVER, &AtomicBool::new(false), &|_| ());
    let len = std::fs::metadata(&tmp).map_or(0, |m| m.len());
    let body = if got == Fetched::Done && len > 0 && len <= MAX_COVER { std::fs::read(&tmp).unwrap_or_default() } else { Vec::new() };
    let _ = std::fs::remove_file(&tmp);
    match got {
        Fetched::Done => {}
        Fetched::Unreachable | Fetched::Unanswered(_) | Fetched::Status(401) => return Cover::Unreachable,
        _ => return Cover::Not,
    }
    let png = if body.starts_with(b"\x89PNG\r\n\x1a\n") {
        body
    } else if body.starts_with(&[0xff, 0xd8, 0xff]) {
        match jpeg_to_png(&body) {
            Some(p) => p,
            None => return Cover::Not,
        }
    } else {
        return Cover::Not;
    };
    // Checked as the shelf reads it: a size it decodes, and every row there (a cut-off file stops part way).
    let check = dir.join(format!(".romm-{}.check.png", entry.id));
    let kept = crate::fsutil::write_atomic(&check, &png).is_ok()
        && crate::game_pictures::acceptable(&check)
        && crate::image::load_image_fitted(&check, 64, 64).is_some()
        && !dest.exists()
        && std::fs::rename(&check, &dest).is_ok();
    let _ = std::fs::remove_file(&check);
    if kept { Cover::Got } else { Cover::Not }
}

/// A cover's path on the server as it goes into the address: each part encoded once, nothing that climbs out of it.
fn server_path(cover: &str) -> Option<String> {
    let parts: Vec<String> = cover.split('/').map(percent_decode).collect();
    if parts.iter().any(|p| p == "." || p == ".." || p.contains(['/', '\\'])) {
        return None;
    }
    Some(parts.iter().map(|p| encode_segment(p)).collect::<Vec<_>>().join("/"))
}

/// An address outside the server a cover may come from (RomM's `url_cover`, a picture at its metadata source): https,
/// a host and no login in it, nothing but plain characters. It is never sent the token.
fn outside_cover(url: &str) -> Option<&str> {
    let rest = url.strip_prefix("https://")?;
    let host = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let plain = url.len() <= 2048 && url.bytes().all(|b| b.is_ascii_graphic() && b != b'"' && b != b'\\');
    (!host.is_empty() && !host.contains('@') && plain).then_some(url)
}

/// Covers [`covers_first`] couldn't get, by server and game: not asked again until the program starts anew.
static COVER_MISSES: Mutex<Option<std::collections::HashSet<(String, u64)>>> = Mutex::new(None);

/// Settings → Games → RomM → **Box art from RomM first** (`romm_shelf::Prefs::romm_first`): before a box art download
/// asks the libretro collection (`game_pictures::run_until`, `run_manual`) or ScreenScraper (`screenscraper::run_until`)
/// for `games` (system id, path on the shelf), the ones the paired RomM has and that have no box art yet get RomM's cover
/// ([`fetch_cover`]). What RomM can't give (a game it doesn't have, one without a cover, a failed download) is left to
/// them as before; a server that doesn't answer ends this part at once. Off or not paired: nothing is asked. A worker's
/// job. How many covers came.
pub fn covers_first(data_dir: &Path, games: &[(String, PathBuf)], stop: &dyn Fn() -> bool) -> usize {
    if games.is_empty() || !crate::romm_shelf::Prefs::load(data_dir).romm_first {
        return 0;
    }
    covers_first_with(&*crate::romm_net::system(), data_dir, games, stop)
}

/// [`covers_first`] through `net` (the platform's, or a test's).
pub fn covers_first_with(net: &dyn Net, data_dir: &Path, games: &[(String, PathBuf)], stop: &dyn Fn() -> bool) -> usize {
    if !crate::romm_shelf::Prefs::load(data_dir).romm_first {
        return 0;
    }
    let (Some(account), Some(token), Some(cat)) = (account(data_dir), token(data_dir), shelf_catalog(data_dir)) else { return 0 };
    let mut got = 0;
    for (system, rom) in games {
        // `stop` is the caller's: a game that starts, a run stopped (`covers::game_on`, `background_io::paused`).
        if stop() {
            break;
        }
        // Box art there already, downloaded or the player's own (`covers::custom`), is never replaced.
        if crate::background_io::exists(crate::covers::active_cover_path(data_dir, system, rom)) {
            continue;
        }
        // A merged shelf (Mega Drive with Genesis) shows the game under another id than its folder's, the list's.
        let own = crate::region_pairs::own_system(system, rom);
        let Some(entry) = cat.find(own, rom).or_else(|| cat.find(system, rom)) else { continue };
        if entry.cover.is_none() && entry.cover_url.is_none() {
            continue;
        }
        let key = (account.server.clone(), entry.id);
        if COVER_MISSES.lock().unwrap_or_else(|e| e.into_inner()).as_ref().is_some_and(|m| m.contains(&key)) {
            continue;
        }
        match cover_into(net, &account.server, &token, data_dir, entry, rom) {
            Cover::Got => got += 1,
            Cover::Not => {
                COVER_MISSES.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(Default::default).insert(key);
            }
            Cover::Unreachable => break,
        }
    }
    if got > 0 {
        println!("romm: {got} covers from RomM before the other sources");
    }
    got
}

fn percent_decode(s: &str) -> String {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() {
            if let Some(v) = s.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok()) {
                out.push(v);
                i += 3;
                continue;
            }
        }
        out.push(b[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn jpeg_to_png(jpeg: &[u8]) -> Option<Vec<u8>> {
    let mut d = jpeg_decoder::Decoder::new(std::io::Cursor::new(jpeg));
    let px = d.decode().ok()?;
    let info = d.info()?;
    let (w, h) = (info.width as u32, info.height as u32);
    if w == 0 || h == 0 || w > 4096 || h > 4096 {
        return None;
    }
    let rgb: Vec<u8> = match info.pixel_format {
        jpeg_decoder::PixelFormat::RGB24 => px,
        jpeg_decoder::PixelFormat::L8 => px.iter().flat_map(|g| [*g, *g, *g]).collect(),
        _ => return None,
    };
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let mut writer = enc.write_header().ok()?;
        writer.write_image_data(&rgb).ok()?;
    }
    Some(out)
}

#[cfg(test)]
#[path = "romm_tests.rs"]
mod tests;
