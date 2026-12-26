//! Pocket Sync on the mini: one game's battery save kept in step with another pocket-ui handheld
//! on the same Wi-Fi, only when the player asks for it (Settings > Connections > Pocket Sync).
//!
//! Security & save-safety guarantees:
//! - CPace-X25519 password-authenticated pairing with mutual key confirmation bound to peer IDs
//!   and protocol version; neither the PIN nor the permanent key ever crosses the network in clear.
//! - RFC 8439 ChaCha20-Poly1305 authenticated-encrypted v2 requests and responses with fresh
//!   per-request 128-bit client/server nonces, pre-body header MACs, and server-issued one-time
//!   challenges for every mutation.
//! - Fixed-buffer incremental HTTP header parsing (`MAX_HEAD`) with per-read deadline checks and
//!   strict rejection of ambiguous framing.
//! - Targeted single-game server query (`GET /game`) keeping peak memory tiny on 128 MB hardware.
//! - Handle-relative (`DirFd`, `O_NOFOLLOW`) path confinement for saves, ROMs, backups, keys
//!   (created exclusively with mode 0600), locks, version records, and transaction journals.
//! - Strict RTC blocking in both directions (including server-side write-lock sidecar verification
//!   on first SRAM push, local GB/GBC MBC3+Timer header detection, and re-checking inside `Gate`).
//! - Durable backup + persisted `tx.json` journal with automatic recovery across crashes between
//!   save rename and version-record commit.

use std::ffi::OsStr;
use std::io::{Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use pocket_ui::fsutil::dirfd::{
    is_plain_relative, open_or_create_root, DirFd, FileLock,
};
use pocket_ui::pocket_sync::crypto::{
    cpace_derive, cpace_generator, eq_ct, hex, open_resp_v2, read_http_body_bounded,
    read_http_head_bounded, seal_req_v2, sign_resp_head_v2, unhex, x25519, HttpReadError,
    AEAD_TAG_LEN, PROTO_V2, PROTO_VERSION,
};
use pocket_ui::pocket_sync::net::{Found, Me, Peer, Peers};
use pocket_ui::pocket_sync::{self as ps, Action, Entry, Versions, Vv};
use serde_json::{json, Value};

/// The other handheld's service port (pocket-ui's).
pub const PORT: u16 = ps::net::PORT;
/// Where "who is there?" goes on the Wi-Fi.
pub const DISCOVERY_PORT: u16 = ps::net::DISCOVERY_PORT;
/// Connecting gives up after this.
const CONNECT: Duration = Duration::from_secs(3);
/// No byte for this long: the connection is gone.
const IO: Duration = Duration::from_secs(8);
/// A whole sync ends after this, whatever it waits for.
pub const WHOLE: Duration = Duration::from_secs(45);
/// The largest index accepted by `parse_index` (tests/compatibility).
pub const MAX_INDEX: usize = 1 << 20;
/// Maximum entries accepted by `parse_index`.
#[cfg_attr(not(test), allow(dead_code))]
const MAX_INDEX_ENTRIES: usize = 4096;
/// Maximum targeted `GET /game` response body.
const MAX_GAME_QUERY: usize = 16 * 1024;
/// Maximum pairing JSON body.
const MAX_PAIR_BODY: usize = 4 * 1024;
/// Maximum local `tx.json` journal size.
const MAX_TX_FILE: u64 = 32 * 1024;
/// The largest battery save synced.
pub const MAX_SAVE: u64 = 1 << 20;
/// Systems whose battery saves are the same bytes in every emulator the handhelds use.
pub const SYSTEMS: [&str; 5] = ["gb", "gbc", "gba", "nes", "snes"];

/// The folder of Pocket Sync's own files: the id, the paired handheld, the record (`<data>/pocket-sync`).
pub fn dir(data: &Path) -> PathBuf {
    data.join("pocket-sync")
}

/// Why a sync did not happen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fail {
    Unreachable,
    TimedOut,
    BusyThere,
    Unpaired,
    Incompatible,
    Bad,
    WrongCode,
    NoCode,
    IndexTooBig,
    System,
    Clock,
    TooBig,
    SizeDiffers,
    Changed,
    NoGameThere,
    Stopped,
    Locked,
    Record,
    Unclear(String),
    Disk(String),
}

/// What one sync did.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Done {
    InStep,
    Sent,
    Fetched,
    KeptHere,
    TookTheirs,
    /// Their save was committed locally, but confirming `/same` with the peer failed; next sync finishes.
    TookTheirsLocal,
    KeptBoth,
    Offered,
    WaitingThere,
    NoSaves,
}

/// The player's answer when a game was played on both handhelds.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Choice {
    KeepHere,
    UseTheirs,
    KeepBoth,
}

/// Played on both handhelds: what the player chooses between, bound to both snapshots.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Question {
    pub here: Entry,
    pub there: Entry,
    /// The other handheld's save, its hash checked.
    pub theirs: Vec<u8>,
}

/// After [`sync`]: done, or a question for the player ([`answer`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Look {
    Done(Done),
    Ask(Box<Question>),
}

// ---------------------------------------------------------------------------------------------------------------
// No write while a game runs.

/// Closed while a game runs: no save is written after [`Gate::close`], which waits for a write under way.
pub struct Gate(Mutex<(bool, u64)>);

impl Default for Gate {
    fn default() -> Self {
        Gate(Mutex::new((true, 0)))
    }
}

impl Gate {
    fn state(&self) -> std::sync::MutexGuard<'_, (bool, u64)> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub fn close(&self) {
        let mut s = self.state();
        s.0 = false;
        s.1 += 1;
    }

    pub fn open(&self) {
        self.state().0 = true;
    }

    pub fn ticket(&self) -> Option<u64> {
        let s = self.state();
        s.0.then_some(s.1)
    }

    fn write<T>(&self, ticket: u64, f: impl FnOnce() -> T) -> Option<T> {
        let s = self.state();
        (s.0 && s.1 == ticket).then(f)
    }
}

// ---------------------------------------------------------------------------------------------------------------
// This handheld, the paired one, CPace-X25519 PAKE v2 pairing.

pub fn device_name() -> &'static str {
    let m = crate::probe::model();
    if m.contains("Flip") {
        "Miyoo Mini Flip"
    } else if m.contains("Mini+") {
        "Miyoo Mini Plus"
    } else {
        "Miyoo Mini"
    }
}

/// Opens (or creates without following symlinks) `<data>/pocket-sync`.
fn open_sync_dir(data: &Path) -> Result<(DirFd, Vec<DirFd>), Fail> {
    open_or_create_root(&dir(data)).map_err(|e| Fail::Disk(e.to_string()))
}

pub fn me(data: &Path) -> Result<Me, Fail> {
    let _ = open_sync_dir(data)?;
    Me::load_or_new(&dir(data), Some(device_name())).map_err(|e| Fail::Disk(e.to_string()))
}

pub fn paired(data: &Path) -> Option<Peer> {
    Peers::load(&dir(data)).0.pop()
}

/// Writes `peers.json` via `DirFd` with exclusive mode `0o600` from creation (never 0644 + chmod).
fn keep_peers(data: &Path, peers: &[Peer]) -> Result<(), Fail> {
    let list: Vec<Value> = peers
        .iter()
        .map(|p| json!({"id": p.id, "name": p.name, "addr": p.addr, "key": hex(&p.key), "v": p.proto}))
        .collect();
    let bytes = json!({"peers": list}).to_string();
    let (dfd, created) = open_sync_dir(data)?;
    dfd.write_atomic_checked(OsStr::new("peers.json"), bytes.as_bytes(), 0o600, false, false, &created)
        .map_err(|e| Fail::Disk(e.to_string()))?;
    Ok(())
}

pub fn forget(data: &Path) -> Result<(), Fail> {
    keep_peers(data, &[])
}

pub fn nearby(wait: Duration) -> Vec<Found> {
    let to = SocketAddr::from(([255, 255, 255, 255], DISCOVERY_PORT));
    ps::net::discover(to, wait).into_iter().filter(|f| f.pairing).collect()
}

/// Pairs with the handheld at `addr` using CPace-X25519 PAKE v2 with mutual key confirmation.
#[cfg_attr(not(test), allow(dead_code))]
pub fn pair(data: &Path, me: &Me, addr: SocketAddr, code: &str, cancel: &Arc<AtomicBool>) -> Result<Peer, Fail> {
    pair_expected(data, me, addr, code, None, cancel)
}

/// [`pair`] additionally binding `expected_id` (from discovery) into the PAKE transcript.
pub fn pair_expected(
    data: &Path,
    me: &Me,
    addr: SocketAddr,
    code: &str,
    expected_id: Option<&str>,
    cancel: &Arc<AtomicBool>,
) -> Result<Peer, Fail> {
    if !ps::net::peer_allowed(addr.ip()) {
        return Err(Fail::Unreachable);
    }
    let stop = Stop::new(cancel.clone(), Duration::from_secs(15));
    let cnonce = random::<16>().map_err(|e| Fail::Disk(e.to_string()))?;
    let mut init_body = json!({
        "v": 2,
        "id": me.id,
        "name": me.name,
        "port": PORT,
        "cnonce": hex(&cnonce),
    });
    if let Some(eid) = expected_id {
        init_body["expected_id"] = Value::from(eid);
    }
    let a1 = exchange_raw(addr, "POST /pair/v2/init HTTP/1.1", &[], init_body.to_string().as_bytes(), MAX_PAIR_BODY, &stop)?;
    let v1: Value = serde_json::from_slice(&a1.body).unwrap_or_default();
    match a1.status {
        200 => {}
        401 | 404 | 426 => return Err(Fail::Incompatible),
        403 if v1["error"].as_str() == Some("wrong code") => return Err(Fail::WrongCode),
        403 if v1["error"].as_str() == Some("wrong peer") => return Err(Fail::Bad),
        403 => return Err(Fail::NoCode),
        _ => return Err(Fail::Bad),
    }
    if v1["v"].as_u64() != Some(PROTO_VERSION as u64) {
        return Err(Fail::Incompatible);
    }
    let hs = v1["hs"].as_str().ok_or(Fail::Bad)?;
    let server_id = v1["id"].as_str().filter(|i| ps::valid_id(i) && *i != me.id).ok_or(Fail::Bad)?.to_string();
    if let Some(eid) = expected_id {
        if server_id != eid {
            return Err(Fail::Bad);
        }
    }
    let snonce: [u8; 16] = v1["snonce"].as_str().and_then(unhex).and_then(|b| b.try_into().ok()).ok_or(Fail::Bad)?;
    let yb: [u8; 32] = v1["yb"].as_str().and_then(unhex).and_then(|b| b.try_into().ok()).ok_or(Fail::Bad)?;

    let gen = cpace_generator(code, &me.id, &server_id, &cnonce, &snonce).ok_or(Fail::Bad)?;
    let ya_scalar = random::<32>().map_err(|e| Fail::Disk(e.to_string()))?;
    let ya = x25519(&ya_scalar, &gen).ok_or(Fail::Bad)?;
    let shared_k = x25519(&ya_scalar, &yb).ok_or(Fail::Bad)?;
    let (client_confirm, expected_server_confirm, peer_key) =
        cpace_derive(&me.id, &server_id, &cnonce, &snonce, &ya, &yb, &shared_k);

    let finish_body = json!({
        "v": 2,
        "hs": hs,
        "ya": hex(&ya),
        "confirm": hex(&client_confirm),
    });
    let a2 = exchange_raw(addr, "POST /pair/v2/finish HTTP/1.1", &[], finish_body.to_string().as_bytes(), MAX_PAIR_BODY, &stop)?;
    let v2: Value = serde_json::from_slice(&a2.body).unwrap_or_default();
    match a2.status {
        200 => {}
        426 => return Err(Fail::Incompatible),
        403 if v2["error"].as_str() == Some("wrong code") => return Err(Fail::WrongCode),
        403 => return Err(Fail::NoCode),
        _ => return Err(Fail::Bad),
    }
    if v2["v"].as_u64() != Some(PROTO_VERSION as u64) {
        return Err(Fail::Incompatible);
    }
    let server_confirm: [u8; 32] = v2["confirm"].as_str().and_then(unhex).and_then(|b| b.try_into().ok()).ok_or(Fail::Bad)?;
    if !eq_ct(&server_confirm, &expected_server_confirm) {
        return Err(Fail::Bad);
    }

    let name: String = v1["name"].as_str().unwrap_or("").chars().filter(|c| !c.is_control()).take(40).collect();
    let name = if name.trim().is_empty() { "Pocket".to_string() } else { name.trim().to_string() };
    let peer = Peer { id: server_id, name, addr: addr.to_string(), key: peer_key, proto: PROTO_VERSION };
    keep_peers(data, std::slice::from_ref(&peer))?;
    Ok(peer)
}

// ---------------------------------------------------------------------------------------------------------------
// The game and its save here (strictly bound to sd DirFd + plain relative paths).

/// One game's save as Pocket Sync sees it here.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Game {
    pub sd: PathBuf,
    pub system: String,
    pub rom: PathBuf,
    pub rel: String,
    pub save: PathBuf,
    pub rtc: PathBuf,
    pub backups: PathBuf,
    rom_rel: PathBuf,
    save_rel: PathBuf,
    rtc_rel: PathBuf,
    backups_rel: PathBuf,
}

impl Game {
    pub fn resolve(sd: &Path, data: &Path, builtin: bool, system: &str, rom: &Path) -> Result<Game, Fail> {
        if !SYSTEMS.contains(&system) {
            return Err(Fail::System);
        }
        let r = crate::core::resolver::Resolver::focused(sd, data, builtin, &[rom]).map_err(Fail::Unclear)?;
        let paths = r.selected(system, rom).map_err(Fail::Unclear)?;
        Game::at(sd, system, rom, paths.srm(), paths.rtc())
    }

    /// Validates that `rom`, `save`, `rtc`, and `backups` are strictly inside `sd` with plain
    /// relative components and zero symlinks along any existing prefix.
    pub fn at(sd: &Path, system: &str, rom: &Path, save: PathBuf, rtc: PathBuf) -> Result<Game, Fail> {
        if !SYSTEMS.contains(&system) {
            return Err(Fail::System);
        }
        let unclear = |w: &str| Fail::Unclear(w.to_string());
        let sd_fd = DirFd::open_root_no_follow(sd).map_err(|_| unclear("Card root is not safe"))?;
        let below = rom.strip_prefix(sd.join("Roms")).map_err(|_| unclear("Game outside the Roms folder"))?;
        let parts: Vec<&str> = below
            .components()
            .map(|c| match c {
                Component::Normal(n) => n.to_str(),
                _ => None,
            })
            .collect::<Option<_>>()
            .ok_or_else(|| unclear("Unclear game path"))?;
        let stem = rom.file_stem().and_then(|s| s.to_str()).ok_or_else(|| unclear("Unclear game name"))?;
        let rel = match parts.as_slice() {
            [_, _] => format!("{system}/{stem}.srm"),
            [_, sub, _] => format!("{system}/{sub}/{stem}.srm"),
            _ => return Err(unclear("Unclear game path")),
        };
        ps::safe_rel(&rel).ok_or_else(|| unclear("Unclear game name"))?;
        let named = |p: &Path, ext: &str| p.file_name().and_then(|n| n.to_str()) == Some(&format!("{stem}.{ext}"));
        if !named(&save, "srm") || !named(&rtc, "rtc") {
            return Err(unclear("The save is not named as its game"));
        }
        let backups = crate::knows::saves_root(sd).join("sync-backups");
        let strip_plain = |p: &Path| -> Result<PathBuf, Fail> {
            let r = p.strip_prefix(sd).map_err(|_| unclear("The save's place is not safe"))?;
            if !is_plain_relative(r) {
                return Err(unclear("The save's place is not safe"));
            }
            check_no_symlinks_under(&sd_fd, r)?;
            Ok(r.to_path_buf())
        };
        let rom_rel = strip_plain(rom)?;
        let save_rel = strip_plain(&save)?;
        let rtc_rel = strip_plain(&rtc)?;
        let backups_rel = strip_plain(&backups)?;
        Ok(Game {
            sd: sd.to_path_buf(),
            system: system.to_string(),
            rom: rom.to_path_buf(),
            rel,
            save,
            rtc,
            backups,
            rom_rel,
            save_rel,
            rtc_rel,
            backups_rel,
        })
    }

    fn stem(&self) -> &str {
        self.save.file_stem().and_then(|s| s.to_str()).unwrap_or("save")
    }

    fn open_sd(&self) -> Result<DirFd, Fail> {
        DirFd::open_root_no_follow(&self.sd).map_err(|_| Fail::Unclear("The save's place is not safe".into()))
    }
}

/// Verifies every existing component along `rel` beneath `root_fd` is not a symlink.
fn check_no_symlinks_under(root_fd: &DirFd, rel: &Path) -> Result<(), Fail> {
    let unsafe_path = || Fail::Unclear("The save's place is not safe".to_string());
    let mut cur = root_fd.try_clone().map_err(|_| unsafe_path())?;
    let comps: Vec<&OsStr> = rel
        .components()
        .map(|c| match c {
            Component::Normal(n) => Ok(n),
            _ => Err(unsafe_path()),
        })
        .collect::<Result<_, _>>()?;
    for (i, comp) in comps.iter().enumerate() {
        let is_last = i + 1 == comps.len();
        match cur.stat_entry(comp) {
            Ok(st) => {
                let kind = st.st_mode as libc::mode_t & libc::S_IFMT;
                if kind == libc::S_IFLNK {
                    return Err(unsafe_path());
                }
                if !is_last {
                    if kind != libc::S_IFDIR {
                        return Err(unsafe_path());
                    }
                    cur = cur.open_subdir(comp).map_err(|_| unsafe_path())?;
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
            Err(e) => return Err(Fail::Disk(e.to_string())),
        }
    }
    Ok(())
}

/// Checks whether a local `.rtc` file exists (exact or case-insensitive) or cannot be inspected
/// cleanly, OR whether a GB/GBC ROM header declares an MBC3+Timer RTC cartridge (`0x0F` / `0x10`).
fn check_no_local_rtc(game: &Game) -> Result<(), Fail> {
    let sd_fd = game.open_sd()?;
    let rtc_parent = game.rtc_rel.parent().unwrap_or_else(|| Path::new(""));
    let rtc_name = game.rtc_rel.file_name().ok_or(Fail::Clock)?;
    match sd_fd.open_rel_dir(rtc_parent) {
        Ok(dir_fd) => match dir_fd.find_entry_ci(rtc_name) {
            Ok(None) => {}
            Ok(Some(_)) => return Err(Fail::Clock),
            // Any I/O or permission error on RTC check fails closed as Clock!
            Err(_) => return Err(Fail::Clock),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(_) => return Err(Fail::Clock),
    }

    // Proactively block GB/GBC MBC3+Timer hardware RTC cartridges even before `.rtc` is written.
    if matches!(game.system.as_str(), "gb" | "gbc") {
        if let Ok((mut rom_f, fid)) = sd_fd.open_rel_dir(game.rom_rel.parent().unwrap_or_else(|| Path::new("")))
            .and_then(|d| d.open_file_read(game.rom_rel.file_name().unwrap_or_default()))
        {
            if fid.size >= 0x150 {
                let mut hdr = [0u8; 0x150];
                if rom_f.read_exact(&mut hdr).is_ok() {
                    // Check classic Nintendo logo prefix at 0x104..0x10C so test blobs aren't misread.
                    const NINTENDO_PREFIX: [u8; 8] = [0xCE, 0xED, 0x66, 0x66, 0xCC, 0x0D, 0x00, 0x0B];
                    if hdr[0x104..0x10C] == NINTENDO_PREFIX && matches!(hdr[0x147], 0x0F | 0x10) {
                        return Err(Fail::Clock);
                    }
                }
            }
        }
    }
    Ok(())
}

/// Reads the save strictly via `sd_fd` (`O_NOFOLLOW`, `S_ISREG`, bounded `<= MAX_SAVE`).
fn read_save_fd(game: &Game) -> Result<Option<(Vec<u8>, u64)>, Fail> {
    let sd_fd = game.open_sd()?;
    let parent_rel = game.save_rel.parent().unwrap_or_else(|| Path::new(""));
    let fname = game.save_rel.file_name().ok_or_else(|| Fail::Unclear("Unclear save path".into()))?;
    let dir_fd = match sd_fd.open_rel_dir(parent_rel) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) if e.raw_os_error() == Some(libc::ELOOP) => return Err(Fail::Unclear("The save's place is not safe".into())),
        Err(e) => return Err(Fail::Disk(e.to_string())),
    };
    match dir_fd.stat_entry(fname) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Fail::Disk(e.to_string())),
        Ok(st) => {
            if (st.st_mode as libc::mode_t & libc::S_IFMT) != libc::S_IFREG {
                return Err(Fail::Unclear("The save is not a plain file".into()));
            }
            if (st.st_size as i64).max(0) as u64 > MAX_SAVE {
                return Err(Fail::TooBig);
            }
        }
    }
    let (file, fid) = dir_fd.open_file_read(fname).map_err(|e| {
        if e.raw_os_error() == Some(libc::ELOOP) || e.kind() == std::io::ErrorKind::InvalidInput {
            Fail::Unclear("The save is not a plain file".into())
        } else {
            Fail::Disk(e.to_string())
        }
    })?;
    if fid.size > MAX_SAVE {
        return Err(Fail::TooBig);
    }
    let mut out = Vec::with_capacity(fid.size as usize);
    file.take(MAX_SAVE + 1).read_to_end(&mut out).map_err(|e| Fail::Disk(e.to_string()))?;
    if out.len() as u64 > MAX_SAVE {
        return Err(Fail::TooBig);
    }
    Ok(Some((out, fid.mtime_sec.max(0) as u64)))
}

/// CRC32 of the ROM file opened strictly via `sd_fd` (`O_NOFOLLOW`, `S_ISREG`).
fn game_crc_fd(game: &Game, stop: &Stop) -> Result<Option<u32>, Fail> {
    let sd_fd = game.open_sd()?;
    let parent_rel = game.rom_rel.parent().unwrap_or_else(|| Path::new(""));
    let fname = match game.rom_rel.file_name() {
        Some(f) => f,
        None => return Ok(None),
    };
    let Ok(dir_fd) = sd_fd.open_rel_dir(parent_rel) else { return Ok(None) };
    let Ok((mut f, fid)) = dir_fd.open_file_read(fname) else { return Ok(None) };
    if fid.size > ps::CRC_MAX {
        return Ok(None);
    }
    let mut h = crc32fast::Hasher::new();
    let mut buf = vec![0u8; 64 << 10];
    loop {
        stop.check()?;
        let n = f.read(&mut buf).map_err(|e| Fail::Disk(e.to_string()))?;
        if n == 0 {
            break;
        }
        h.update(&buf[..n]);
    }
    Ok(Some(h.finalize()))
}

fn entry_here(game: &Game, bytes: &[u8], mtime: u64, crc: Option<u32>) -> Entry {
    let (system, stem, ext) = split(&game.rel);
    Entry {
        rel: game.rel.clone(),
        system,
        stem,
        ext,
        crc,
        size: bytes.len() as u64,
        mtime,
        sha: ps::sha256_hex(bytes),
        vv: Vv::new(),
        asking: None,
        marks: Vec::new(),
        open_copy: false,
    }
}

fn split(rel: &str) -> (String, String, String) {
    let system = rel.split('/').next().unwrap_or_default().to_string();
    let file = rel.rsplit('/').next().unwrap_or_default();
    let (stem, ext) = file.rsplit_once('.').unwrap_or((file, ""));
    (system, stem.to_string(), ext.to_ascii_lowercase())
}

/// Durable, read-back verified backup into `<backups>/<YYYY-MM-DD>/<stem>.<HHMMSS>-<who>.srm`
/// via `sd_fd` (`O_NOFOLLOW`, `RENAME_NOREPLACE`, syncing the ENTIRE newly created directory chain).
pub fn backup(game: &Game, who: &str, bytes: &[u8]) -> Result<PathBuf, Fail> {
    let sd_fd = game.open_sd()?;
    let now = now_secs();
    let (y, m, d) = pocket_ui::civil_date::civil((now / 86_400) as i64);
    let t = now % 86_400;
    let day_name = format!("{y:04}-{m:02}-{d:02}");
    let day_rel = game.backups_rel.join(&day_name);
    check_no_symlinks_under(&sd_fd, &day_rel)?;
    let (day_fd, created) = sd_fd.ensure_rel_dir(&day_rel).map_err(|e| {
        if e.raw_os_error() == Some(libc::ELOOP) {
            Fail::Unclear("The backup folder is not safe".into())
        } else {
            Fail::Disk(e.to_string())
        }
    })?;
    let who: String = who.chars().filter(char::is_ascii_alphanumeric).take(16).collect();
    for n in 1..100 {
        let more = if n == 1 { String::new() } else { format!("-{n}") };
        let fname = format!("{}.{:02}{:02}{:02}-{who}{more}.srm", game.stem(), t / 3600, t % 3600 / 60, t % 60);
        match day_fd.write_atomic_checked(OsStr::new(&fname), bytes, 0o644, true, true, &created) {
            Ok(true) => return Ok(game.backups.join(&day_name).join(&fname)),
            Ok(false) => continue,
            Err(e) => return Err(Fail::Disk(e.to_string())),
        }
    }
    Err(Fail::Disk("no free backup name".into()))
}

// ---------------------------------------------------------------------------------------------------------------
// Record (`<data>/pocket-sync/versions.json`) and persisted Save+Record transaction journal (`tx.json`).

fn record<T>(data: &Path, me: &Me, f: impl FnOnce(&mut Versions, &str) -> Result<T, Fail>) -> Result<T, Fail> {
    let _ = open_sync_dir(data)?;
    let path = dir(data).join("versions.json");
    let salt = random::<2>().map(|b| hex(&b).to_uppercase()).unwrap_or_default();
    let mut v = Versions::open(&path, &me.id, &salt).map_err(|_| Fail::Record)?;
    let before = v.clone();
    let writer = v.writer(&me.id).to_string();
    let out = f(&mut v, &writer)?;
    if v != before {
        v.save(&path).map_err(|e| Fail::Disk(e.to_string()))?;
    }
    Ok(out)
}

#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct SyncTx {
    version: u32,
    rel: String,
    save_rel: String,
    expected_old_sha: Option<String>,
    new_sha: String,
    rec_sha: String,
    rec_vv: String,
    rec_asking: Option<String>,
    rec_marks: Vec<String>,
    rec_orphan: bool,
}

#[cfg(test)]
thread_local! {
    /// Tests: aborts right after save write and before `versions.json` commit to simulate a crash.
    static CRASH_BEFORE_RECORD: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

#[cfg(test)]
pub(crate) fn set_crash_before_record(on: bool) {
    CRASH_BEFORE_RECORD.set(on);
}

/// Recovers any pending save+record transaction left behind by a power cut between save rename and
/// `versions.json` commit. Runs automatically at page open and before every sync or conflict answer.
pub fn recover_pending(sd: &Path, data: &Path, me: &Me) -> Result<bool, Fail> {
    let sync_dir = match DirFd::open_root_allow_mount(&dir(data)) {
        Ok(d) => d,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(Fail::Disk(e.to_string())),
    };
    let raw = match sync_dir.read_file_bounded(OsStr::new("tx.json"), MAX_TX_FILE) {
        Ok(b) => b,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(_) => return Err(Fail::Record),
    };
    let tx: SyncTx = serde_json::from_slice(&raw).map_err(|_| Fail::Record)?;
    if tx.version != 1 || ps::safe_rel(&tx.rel).is_none() || !is_plain_relative(Path::new(&tx.save_rel)) {
        return Err(Fail::Record);
    }
    let sd_fd = DirFd::open_root_no_follow(sd).map_err(|_| Fail::Unclear("Card root is not safe".into()))?;
    let current_sha = match sd_fd.read_rel_file_bounded(Path::new(&tx.save_rel), MAX_SAVE) {
        Ok((bytes, _)) => Some(ps::sha256_hex(&bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
        Err(e) => return Err(Fail::Disk(e.to_string())),
    };

    if current_sha.as_deref() == Some(tx.new_sha.as_str()) {
        // Save rename completed before the crash: finish committing the exact new Rec to versions.json!
        let vv = ps::vv_parse(&tx.rec_vv).ok_or(Fail::Record)?;
        let asking = match &tx.rec_asking {
            Some(a) => Some(ps::vv_parse(a).ok_or(Fail::Record)?),
            None => None,
        };
        let marks: Vec<Vv> = tx
            .rec_marks
            .iter()
            .map(|m| ps::vv_parse(m))
            .collect::<Option<Vec<_>>>()
            .ok_or(Fail::Record)?;
        let rec = ps::Rec { sha: tx.rec_sha, vv, asking, marks, orphan: tx.rec_orphan };
        record(data, me, |v, _| {
            v.0.insert(tx.rel.clone(), rec);
            Ok(())
        })?;
        let _ = sync_dir.unlink_file(OsStr::new("tx.json"));
        let _ = sync_dir.sync_checked();
        return Ok(true);
    }
    if current_sha == tx.expected_old_sha {
        // Crash happened before save rename: disk save is still old, remove stale tx journal.
        let _ = sync_dir.unlink_file(OsStr::new("tx.json"));
        let _ = sync_dir.sync_checked();
        return Ok(true);
    }
    // Unexpected bytes on disk while a tx was pending: refuse rather than silently corrupt history.
    Err(Fail::Record)
}

/// Atomically commits a local save write together with its `versions.json` record update via the
/// durable `tx.json` journal.
fn commit_save_and_record(
    data: &Path,
    me: &Me,
    game: &Game,
    old_bytes: Option<&[u8]>,
    new_bytes: &[u8],
    new_rec: ps::Rec,
) -> Result<(), Fail> {
    let expected_old_sha = old_bytes.map(ps::sha256_hex);
    let new_sha = ps::sha256_hex(new_bytes);
    // 1. Durable, read-back verified backup of existing save (including full directory chain sync).
    if let Some(old) = old_bytes {
        backup(game, "here", old)?;
    }

    // 2. Persist `tx.json` durably BEFORE replacing the save on disk.
    let (sync_dir, sync_created) = open_sync_dir(data)?;
    let tx = SyncTx {
        version: 1,
        rel: game.rel.clone(),
        save_rel: game.save_rel.to_string_lossy().into_owned(),
        expected_old_sha,
        new_sha,
        rec_sha: new_rec.sha.clone(),
        rec_vv: ps::vv_str(&new_rec.vv),
        rec_asking: new_rec.asking.as_ref().map(ps::vv_str),
        rec_marks: new_rec.marks.iter().map(ps::vv_str).collect(),
        rec_orphan: new_rec.orphan,
    };
    let tx_bytes = serde_json::to_vec(&tx).map_err(|e| Fail::Disk(e.to_string()))?;
    sync_dir
        .write_atomic_checked(OsStr::new("tx.json"), &tx_bytes, 0o600, false, false, &sync_created)
        .map_err(|e| Fail::Disk(e.to_string()))?;

    // 3. Write the new save via `sd_fd` with `O_NOFOLLOW`, read-back verification, and full dir sync.
    let sd_fd = game.open_sd()?;
    let parent_rel = game.save_rel.parent().unwrap_or_else(|| Path::new(""));
    let fname = game.save_rel.file_name().ok_or_else(|| Fail::Unclear("Unclear save path".into()))?;
    let (save_dir, created) = sd_fd.ensure_rel_dir(parent_rel).map_err(|e| {
        if e.raw_os_error() == Some(libc::ELOOP) {
            Fail::Unclear("The save's place is not safe".into())
        } else {
            Fail::Disk(e.to_string())
        }
    })?;
    let no_replace = old_bytes.is_none();
    let placed = save_dir
        .write_atomic_checked(fname, new_bytes, 0o644, no_replace, true, &created)
        .map_err(|e| Fail::Disk(e.to_string()))?;
    if !placed {
        let _ = sync_dir.unlink_file(OsStr::new("tx.json"));
        let _ = sync_dir.sync_checked();
        return Err(Fail::Changed);
    }

    #[cfg(test)]
    if CRASH_BEFORE_RECORD.with(|c| c.replace(false)) {
        return Err(Fail::Disk("simulated crash after save rename before record commit".into()));
    }

    // 4. Commit updated `versions.json` durably.
    record(data, me, |v, _| {
        v.0.insert(game.rel.clone(), new_rec);
        Ok(())
    })?;

    // 5. Remove `tx.json` cleanly now that both save and record are durable.
    let _ = sync_dir.unlink_file(OsStr::new("tx.json"));
    let _ = sync_dir.sync_checked();
    Ok(())
}

// ---------------------------------------------------------------------------------------------------------------
// Targeted single-game query (`GET /game`) & sync orchestration.

pub struct Ctx<'a> {
    pub data: &'a Path,
    pub me: &'a Me,
    pub peer: &'a Peer,
    pub gate: &'a Gate,
    pub cancel: Arc<AtomicBool>,
}

struct RemoteGame {
    busy: bool,
    has_rom: bool,
    ambiguous: bool,
    has_rtc: bool,
    unreadable: bool,
    owned_elsewhere: bool,
    target_rel: Option<String>,
    format: String,
    save: Option<Entry>,
    challenge: String,
}

fn query_remote_game(link: &Link, game: &Game, crc: Option<u32>) -> Result<RemoteGame, Fail> {
    let mut target = format!(
        "/game?system={}&rel={}&stem={}&ext=srm",
        pct_encode(&game.system),
        pct_encode(&game.rel),
        pct_encode(game.stem()),
    );
    if let Some(c) = crc {
        target.push_str(&format!("&crc={c:08x}"));
    }
    let (st, headers, body) = link.call("GET", &target, b"", MAX_GAME_QUERY, "")?;
    if st != 200 {
        return Err(if st == 409 { Fail::Record } else { Fail::Bad });
    }
    let v: Value = serde_json::from_slice(&body).map_err(|_| Fail::Bad)?;
    let busy = v["busy"].as_bool().unwrap_or(false);
    let has_rom = v["has_rom"].as_bool().unwrap_or(false);
    let ambiguous = v["ambiguous"].as_bool().unwrap_or(false);
    let has_rtc = v["has_rtc"].as_bool().unwrap_or(false);
    let unreadable = v["unreadable"].as_bool().unwrap_or(false);
    let owned_elsewhere = v["owned_elsewhere"].as_bool().unwrap_or(false);
    let target_rel = v["target_rel"].as_str().filter(|r| ps::safe_rel(r).is_some()).map(str::to_string);
    let format = v["format"].as_str().unwrap_or("").to_ascii_lowercase();
    let save = match &v["save"] {
        Value::Null => None,
        other => Some(Entry::from_json(other).ok_or(Fail::Bad)?),
    };
    let challenge = headers.get("x-pocket-challenge").cloned().unwrap_or_default();
    Ok(RemoteGame { busy, has_rom, ambiguous, has_rtc, unreadable, owned_elsewhere, target_rel, format, save, challenge })
}

/// One game's sync with the paired handheld using targeted `GET /game`, authenticated encryption,
/// strict RTC & format guards, and transactional commit.
pub fn sync(ctx: &Ctx, game: &Game) -> Result<Look, Fail> {
    if !ctx.peer.is_v2() {
        return Err(Fail::Unpaired);
    }
    let stop = Stop::new(ctx.cancel.clone(), WHOLE);
    let ticket = ctx.gate.ticket().ok_or(Fail::Stopped)?;
    let _lock = lock(ctx.data)?;
    recover_pending(&game.sd, ctx.data, ctx.me)?;
    check_no_local_rtc(game)?;

    let crc = game_crc_fd(game, &stop)?;
    let here = match read_save_fd(game)? {
        None => None,
        Some((bytes, mtime)) => {
            let mut e = entry_here(game, &bytes, mtime, crc);
            let rec = record(ctx.data, ctx.me, |v, writer| {
                let r = ps::bookkeep(writer, v.0.get(&e.rel), &e.sha, false);
                v.0.insert(e.rel.clone(), r.clone());
                Ok(r)
            })?;
            (e.vv, e.asking, e.marks) = (rec.vv, rec.asking, rec.marks);
            Some(e)
        }
    };

    let link = Link { peer: ctx.peer, me: &ctx.me.id, stop: &stop };
    let rg = query_remote_game(&link, game, crc)?;
    if rg.busy {
        return Err(Fail::BusyThere);
    }
    if rg.has_rtc {
        return Err(Fail::Clock);
    }
    if rg.owned_elsewhere {
        return Err(Fail::Unclear("Another sync owns this game there".into()));
    }
    if rg.ambiguous {
        return Err(Fail::Unclear("More than one matching game on the other handheld".into()));
    }
    if rg.unreadable {
        return Err(Fail::Bad);
    }
    if rg.format != "srm" {
        return Err(Fail::Unclear("Incompatible save format on the other handheld".into()));
    }
    if let Some(r) = &rg.save {
        if r.ext != "srm" {
            return Err(Fail::Unclear("Incompatible save format on the other handheld".into()));
        }
        if r.size > MAX_SAVE {
            return Err(Fail::TooBig);
        }
    }

    let (l, r) = match (here, rg.save) {
        (None, None) => return Ok(Look::Done(Done::NoSaves)),
        (Some(l), None) => {
            if !rg.has_rom {
                return Err(Fail::NoGameThere);
            }
            let target_rel = rg.target_rel.as_deref();
            return push(ctx, &link, game, &l, target_rel, None, &rg.challenge).map(Look::Done);
        }
        (None, Some(r)) => {
            let theirs = fetch(&link, &r)?;
            take(ctx, game, ticket, &stop, None, &r, &theirs)?;
            return Ok(Look::Done(Done::Fetched));
        }
        (Some(l), Some(r)) => (l, r),
    };
    if l.sha != r.sha && l.size != r.size {
        return Err(Fail::SizeDiffers);
    }
    match ps::decide(&l, &r) {
        Action::Same { .. } => {
            let differs = l.vv != r.vv || l.marks != r.marks || r.asking.is_some();
            if differs {
                record(ctx.data, ctx.me, |v, _| {
                    if let Some(rec) = v.0.get_mut(&l.rel).filter(|x| x.sha == l.sha) {
                        ps::same(rec, &r);
                    }
                    Ok(())
                })?;
                let body = json!({"rel": r.rel, "entry": l.to_json(), "no_rtc": true}).to_string();
                let (st, _, _) = link.call("POST", "/same", body.as_bytes(), 4096, &rg.challenge)?;
                if st == 409 {
                    return Err(Fail::Changed);
                }
                if st != 200 {
                    return Err(Fail::Bad);
                }
            }
            Ok(Look::Done(Done::InStep))
        }
        Action::Push { expect } => push(ctx, &link, game, &l, Some(&r.rel), expect.as_deref(), &rg.challenge).map(Look::Done),
        Action::Pull => {
            let theirs = fetch(&link, &r)?;
            take(ctx, game, ticket, &stop, Some(&l), &r, &theirs)?;
            Ok(Look::Done(Done::Fetched))
        }
        Action::Conflict => {
            let theirs = fetch(&link, &r)?;
            if theirs.len() as u64 != l.size {
                return Err(Fail::SizeDiffers);
            }
            Ok(Look::Ask(Box::new(Question { here: l, there: r, theirs })))
        }
        Action::Offer => {
            check_no_local_rtc(game)?;
            let (bytes, _) = read_save_fd(game)?.filter(|(b, _)| ps::sha256_hex(b) == l.sha).ok_or(Fail::Changed)?;
            let mut e = l.clone();
            e.rel = r.rel.clone();
            let (st, _, body) = link.call("POST", &format!("/offer?{}&no_rtc=1", entry_query(&e)), &bytes, 4096, &rg.challenge)?;
            if st == 409 {
                return Err(Fail::Changed);
            }
            let whole = (st == 200)
                .then(|| std::str::from_utf8(&body).ok().and_then(ps::vv_parse))
                .flatten()
                .ok_or(Fail::Bad)?;
            record(ctx.data, ctx.me, |v, _| {
                if let Some(rec) = v.0.get_mut(&l.rel) {
                    ps::mark(rec, &l.sha, &whole);
                }
                Ok(())
            })?;
            Ok(Look::Done(Done::Offered))
        }
        Action::Waiting { .. } => Ok(Look::Done(Done::WaitingThere)),
    }
}

/// The player's choice for a game played on both handhelds ([`Look::Ask`]).
/// Re-verifies BOTH local and remote snapshots, checks RTC inside the gate, honors cancellation
/// before commit, commits via `SyncTx`, and explicitly validates `/same` status.
pub fn answer(ctx: &Ctx, game: &Game, q: &Question, choice: Choice) -> Result<Done, Fail> {
    if !ctx.peer.is_v2() {
        return Err(Fail::Unpaired);
    }
    let stop = Stop::new(ctx.cancel.clone(), WHOLE);
    let ticket = ctx.gate.ticket().ok_or(Fail::Stopped)?;
    let _lock = lock(ctx.data)?;
    recover_pending(&game.sd, ctx.data, ctx.me)?;
    check_no_local_rtc(game)?;

    let (l, r) = (&q.here, &q.there);
    if ps::sha256_hex(&q.theirs) != r.sha {
        return Err(Fail::Bad);
    }
    let (ours, _) = read_save_fd(game)?.filter(|(b, _)| ps::sha256_hex(b) == l.sha).ok_or(Fail::Changed)?;
    let who = ctx.peer.name.chars().filter(char::is_ascii_alphanumeric).take(12).collect::<String>();
    let link = Link { peer: ctx.peer, me: &ctx.me.id, stop: &stop };

    match choice {
        Choice::KeepBoth => {
            stop.check()?;
            backup(game, &format!("from{who}"), &q.theirs)?;
            Ok(Done::KeptBoth)
        }
        Choice::KeepHere => {
            stop.check()?;
            let crc = game_crc_fd(game, &stop)?;
            let rg = query_remote_game(&link, game, crc)?;
            if rg.busy {
                return Err(Fail::BusyThere);
            }
            if rg.has_rtc {
                return Err(Fail::Clock);
            }
            // Confirm remote save still matches the snapshot shown in the question!
            if rg.save.as_ref().is_none_or(|cur| cur.sha != r.sha || cur.vv != r.vv) {
                return Err(Fail::Changed);
            }
            backup(game, &format!("from{who}"), &q.theirs)?;
            let rec = record(ctx.data, ctx.me, |v, writer| {
                let before = v.0.get(&l.rel);
                if before.is_some_and(|b| b.vv != l.vv) {
                    return Err(Fail::Changed);
                }
                let (mut rec, _) = ps::conflict_found(before, l, r);
                ps::chose(&mut rec, &l.sha, writer);
                v.0.insert(l.rel.clone(), rec.clone());
                Ok(rec)
            })?;
            let mut e = l.clone();
            (e.vv, e.marks, e.asking) = (rec.vv, rec.marks, None);
            push(ctx, &link, game, &e, Some(&r.rel), Some(&r.sha), &rg.challenge)?;
            Ok(Done::KeptHere)
        }
        Choice::UseTheirs => {
            stop.check()?;
            // Confirm remote save & vector immediately BEFORE touching the local save!
            let crc = game_crc_fd(game, &stop)?;
            let rg = query_remote_game(&link, game, crc)?;
            if rg.busy {
                return Err(Fail::BusyThere);
            }
            if rg.has_rtc {
                return Err(Fail::Clock);
            }
            if rg.save.as_ref().is_none_or(|cur| cur.sha != r.sha || cur.vv != r.vv) {
                return Err(Fail::Changed);
            }
            let rec = ctx
                .gate
                .write(ticket, || -> Result<ps::Rec, Fail> {
                    stop.check()?;
                    check_no_local_rtc(game)?;
                    let now = read_save_fd(game)?;
                    if now.as_ref().map(|(b, _)| b.as_slice()) != Some(ours.as_slice()) {
                        return Err(Fail::Changed);
                    }
                    // Verify local record vector STILL matches snapshot `l.vv` under the gate!
                    let new_rec = record(ctx.data, ctx.me, |v, writer| {
                        let before = v.0.get(&l.rel);
                        if !before.is_some_and(|b| b.vv == l.vv) {
                            return Err(Fail::Changed);
                        }
                        let (mut rec, _) = ps::conflict_found(before, l, r);
                        ps::chose(&mut rec, &r.sha, writer);
                        Ok(rec)
                    })?;
                    commit_save_and_record(ctx.data, ctx.me, game, Some(&ours), &q.theirs, new_rec.clone())?;
                    Ok(new_rec)
                })
                .unwrap_or(Err(Fail::Stopped))?;

            let mut e = r.clone();
            (e.rel, e.vv, e.marks, e.asking) = (l.rel.clone(), rec.vv, rec.marks, None);
            let body = json!({"rel": r.rel, "entry": e.to_json(), "no_rtc": true}).to_string();
            match link.call("POST", "/same", body.as_bytes(), 4096, &rg.challenge) {
                Ok((200, _, _)) => Ok(Done::TookTheirs),
                // Local save was already updated; report honestly instead of claiming full convergence or failure!
                _ => Ok(Done::TookTheirsLocal),
            }
        }
    }
}

/// Ours goes there, enforcing `no_rtc=1` (and `require_rom=1` on first push) under the server's write lock.
fn push(
    ctx: &Ctx,
    link: &Link,
    game: &Game,
    l: &Entry,
    target_rel: Option<&str>,
    expect: Option<&str>,
    challenge: &str,
) -> Result<Done, Fail> {
    let _ = ctx;
    check_no_local_rtc(game)?;
    let (bytes, _) = read_save_fd(game)?.filter(|(b, _)| ps::sha256_hex(b) == l.sha).ok_or(Fail::Changed)?;
    let mut e = l.clone();
    if let Some(tr) = target_rel {
        e.rel = tr.to_string();
    }
    let exp = expect.unwrap_or("none");
    let req_rom = if exp == "none" { "&require_rom=1" } else { "" };
    let t = format!("/file?{}&expect={exp}&no_rtc=1{req_rom}", entry_query(&e));
    let (st, _, resp_body) = link.call("PUT", &t, &bytes, 4096, challenge)?;
    match st {
        200 => Ok(Done::Sent),
        409 if resp_body == b"clock sidecar present" => Err(Fail::Clock),
        409 => Err(Fail::Changed),
        404 => Err(Fail::NoGameThere),
        _ => Err(Fail::Bad),
    }
}

/// Their save, encrypted in transit and hash-checked against the query entry.
fn fetch(link: &Link, r: &Entry) -> Result<Vec<u8>, Fail> {
    let (st, _, bytes) = link.call("GET", &format!("/file?rel={}", pct_encode(&r.rel)), b"", MAX_SAVE as usize, "")?;
    if st != 200 || ps::sha256_hex(&bytes) != r.sha {
        return Err(Fail::Bad);
    }
    Ok(bytes)
}

/// Commits their save locally inside `Gate`, checking cancel flag and RTC absence right before
/// transactional backup + journal + write + record commit.
fn take(
    ctx: &Ctx,
    game: &Game,
    ticket: u64,
    stop: &Stop,
    l: Option<&Entry>,
    r: &Entry,
    theirs: &[u8],
) -> Result<(), Fail> {
    if ps::sha256_hex(theirs) != r.sha || theirs.len() as u64 > MAX_SAVE {
        return Err(Fail::Bad);
    }
    if l.is_some_and(|l| l.size != theirs.len() as u64) {
        return Err(Fail::SizeDiffers);
    }
    ctx.gate
        .write(ticket, || {
            stop.check()?;
            let _card = card_lock(game, ctx.data)?;
            check_no_local_rtc(game)?;
            let now = read_save_fd(game)?;
            if now.as_ref().map(|(b, _)| ps::sha256_hex(b)) != l.map(|l| l.sha.clone()) {
                return Err(Fail::Changed);
            }
            let new_rec = record(ctx.data, ctx.me, |v, _| {
                let before = v.0.get(&game.rel).cloned();
                if let Some(l) = l {
                    if !before.as_ref().is_some_and(|b| b.vv == l.vv && ps::le(&b.vv, &r.vv)) {
                        return Err(Fail::Changed);
                    }
                }
                Ok(ps::received(before.as_ref(), r))
            })?;
            commit_save_and_record(ctx.data, ctx.me, game, now.as_ref().map(|(b, _)| b.as_slice()), theirs, new_rec)
        })
        .unwrap_or(Err(Fail::Stopped))
}

/// Streaming index parser with strict entry count and field-length bounds.
#[cfg_attr(not(test), allow(dead_code))]
pub fn parse_index(body: &[u8], system: &str) -> Result<(bool, Vec<Entry>), Fail> {
    use serde::de::{DeserializeSeed, Deserializer, IgnoredAny, MapAccess, SeqAccess, Visitor};

    if body.len() > MAX_INDEX {
        return Err(Fail::IndexTooBig);
    }

    #[derive(serde::Deserialize)]
    struct Raw {
        rel: String,
        #[serde(default)]
        crc: Option<u64>,
        size: u64,
        #[serde(default)]
        mtime: Option<u64>,
        sha: String,
        vv: String,
        #[serde(default)]
        asking: Option<String>,
        #[serde(default)]
        marks: Option<Vec<String>>,
    }

    struct Saves<'a>(&'a str);
    impl<'de> DeserializeSeed<'de> for Saves<'_> {
        type Value = Vec<Entry>;
        fn deserialize<D: Deserializer<'de>>(self, d: D) -> Result<Vec<Entry>, D::Error> {
            d.deserialize_seq(self)
        }
    }
    impl<'de> Visitor<'de> for Saves<'_> {
        type Value = Vec<Entry>;
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("saves")
        }
        fn visit_seq<A: SeqAccess<'de>>(self, mut seq: A) -> Result<Vec<Entry>, A::Error> {
            let mut out = Vec::new();
            let mut seen = 0usize;
            while let Some(raw) = seq.next_element::<Raw>()? {
                seen += 1;
                if seen > MAX_INDEX_ENTRIES {
                    return Err(serde::de::Error::custom("too many index entries"));
                }
                if raw.rel.len() > 256 || raw.vv.len() > 512 || raw.sha.len() != 64 {
                    continue;
                }
                if !raw.rel.split('/').next().is_some_and(|s| s.eq_ignore_ascii_case(self.0)) {
                    continue;
                }
                let v = json!({"rel": raw.rel, "crc": raw.crc, "size": raw.size, "mtime": raw.mtime.unwrap_or(0), "sha": raw.sha,
                               "vv": raw.vv, "asking": raw.asking, "marks": raw.marks.unwrap_or_default()});
                if let Some(e) = Entry::from_json(&v) {
                    out.push(e);
                }
            }
            Ok(out)
        }
    }

    struct Index<'a>(&'a str);
    impl<'de> Visitor<'de> for Index<'_> {
        type Value = (bool, Vec<Entry>);
        fn expecting(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
            f.write_str("an index")
        }
        fn visit_map<A: MapAccess<'de>>(self, mut map: A) -> Result<(bool, Vec<Entry>), A::Error> {
            let (mut busy, mut saves) = (false, Vec::new());
            while let Some(k) = map.next_key::<String>()? {
                match k.as_str() {
                    "busy" => busy = map.next_value::<Option<bool>>()?.unwrap_or(false),
                    "saves" => saves = map.next_value_seed(Saves(self.0))?,
                    _ => {
                        map.next_value::<IgnoredAny>()?;
                    }
                }
            }
            Ok((busy, saves))
        }
    }

    let mut de = serde_json::Deserializer::from_slice(body);
    let out = de.deserialize_map(Index(system)).map_err(|_| Fail::Bad)?;
    de.end().map_err(|_| Fail::Bad)?;
    Ok(out)
}

/// The card's player lock (`savecare`) around the one write of a live save: RomM's sync, the built-in player and a
/// restore never write the same save meanwhile, and an interrupted restore or import is finished first (a journal
/// that does not recover: nothing is written).
fn card_lock(game: &Game, data: &Path) -> Result<crate::core::saves::FlockGuard, Fail> {
    if !crate::savecare::on_card(&game.sd, data) {
        return Err(Fail::Disk("The app's data is not on the card".into()));
    }
    let lock = crate::savecare::lock(&game.sd, data).map_err(|_| Fail::Locked)?;
    crate::savecare::recover_locked(&game.sd, data).map_err(Fail::Disk)?;
    Ok(lock)
}

fn lock(data: &Path) -> Result<FileLock, Fail> {
    let (dfd, _) = open_sync_dir(data)?;
    dfd.try_flock_exclusive(OsStr::new("sync.lock")).map_err(|e| {
        if e.kind() == std::io::ErrorKind::WouldBlock {
            Fail::Locked
        } else {
            Fail::Disk(e.to_string())
        }
    })
}

// ---------------------------------------------------------------------------------------------------------------
// Bounded HTTP & v2 authenticated-encrypted wire client.

pub struct Stop {
    cancel: Arc<AtomicBool>,
    until: Instant,
}

impl Stop {
    pub fn new(cancel: Arc<AtomicBool>, whole: Duration) -> Stop {
        Stop { cancel, until: Instant::now() + whole }
    }

    fn check(&self) -> Result<(), Fail> {
        if self.cancel.load(Ordering::Relaxed) {
            return Err(Fail::Stopped);
        }
        if Instant::now() >= self.until {
            return Err(Fail::TimedOut);
        }
        Ok(())
    }

    fn left(&self, most: Duration) -> Result<Duration, Fail> {
        self.check()?;
        Ok(self.until.saturating_duration_since(Instant::now()).min(most).max(Duration::from_millis(50)))
    }
}

type Reply = (u16, std::collections::BTreeMap<String, String>, Vec<u8>);

struct RawAnswer {
    status: u16,
    _headers: std::collections::BTreeMap<String, String>,
    body: Vec<u8>,
}

fn gone(e: std::io::Error) -> Fail {
    match e.kind() {
        std::io::ErrorKind::TimedOut | std::io::ErrorKind::WouldBlock => Fail::TimedOut,
        _ => Fail::Unreachable,
    }
}

fn map_http_err(e: HttpReadError, max: usize) -> Fail {
    match e {
        HttpReadError::TimedOut => Fail::TimedOut,
        HttpReadError::Stopped => Fail::Stopped,
        HttpReadError::Disconnected => Fail::Unreachable,
        HttpReadError::BodyTooLarge => {
            if max == MAX_INDEX
                || max == MAX_INDEX + AEAD_TAG_LEN
                || max == MAX_GAME_QUERY
                || max == MAX_GAME_QUERY + AEAD_TAG_LEN
            {
                Fail::IndexTooBig
            } else if max == MAX_SAVE as usize || max == MAX_SAVE as usize + AEAD_TAG_LEN {
                Fail::TooBig
            } else {
                Fail::Bad
            }
        }
        HttpReadError::HeaderTooLarge | HttpReadError::BadFraming => Fail::Bad,
    }
}

/// Plain bounded exchange used only for CPace v2 pairing (header capped at 16 KiB, body capped at `max`).
fn exchange_raw(
    addr: SocketAddr,
    first: &str,
    headers: &[(&str, String)],
    body: &[u8],
    max: usize,
    stop: &Stop,
) -> Result<RawAnswer, Fail> {
    let mut s = TcpStream::connect_timeout(&addr, stop.left(CONNECT)?).map_err(gone)?;
    let io = stop.left(IO)?;
    s.set_read_timeout(Some(io)).map_err(gone)?;
    s.set_write_timeout(Some(io)).map_err(gone)?;
    let mut h = format!("{first}\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
    for (k, v) in headers {
        h.push_str(&format!("{k}: {v}\r\n"));
    }
    h.push_str("\r\n");
    s.write_all(h.as_bytes()).map_err(gone)?;
    s.write_all(body).map_err(gone)?;

    let head = read_http_head_bounded(&mut s, stop.until, IO, || stop.cancel.load(Ordering::Relaxed))
        .map_err(|e| map_http_err(e, max))?;
    let status: u16 = head.first.split(' ').nth(1).and_then(|v| v.trim().parse().ok()).ok_or(Fail::Bad)?;
    let out = read_http_body_bounded(
        &mut s,
        head.leftover,
        head.content_length,
        max,
        stop.until,
        IO,
        || stop.cancel.load(Ordering::Relaxed),
    )
    .map_err(|e| map_http_err(e, max))?;
    Ok(RawAnswer { status, _headers: head.headers, body: out })
}

struct Link<'a> {
    peer: &'a Peer,
    me: &'a str,
    stop: &'a Stop,
}

impl Link<'_> {
    fn call(&self, method: &str, target: &str, body: &[u8], max_plain: usize, challenge: &str) -> Result<Reply, Fail> {
        let addr: SocketAddr = self.peer.addr.parse().map_err(|_| Fail::Unreachable)?;
        if !ps::net::peer_allowed(addr.ip()) {
            return Err(Fail::Unreachable);
        }
        let cnonce = hex(&random::<16>().map_err(|e| Fail::Disk(e.to_string()))?);
        let (ct, req_head_sig) = seal_req_v2(&self.peer.key, self.me, &self.peer.id, method, target, &cnonce, challenge, body);
        let mut req_headers = vec![
            ("X-Pocket-Proto", PROTO_V2.to_string()),
            ("X-Pocket-Id", self.me.to_string()),
            ("X-Pocket-To", self.peer.id.clone()),
            ("X-Pocket-Nonce", cnonce.clone()),
            ("X-Pocket-Head-Sig", req_head_sig.clone()),
        ];
        if !challenge.is_empty() {
            req_headers.push(("X-Pocket-Challenge", challenge.to_string()));
        }

        let mut s = TcpStream::connect_timeout(&addr, self.stop.left(CONNECT)?).map_err(gone)?;
        let io = self.stop.left(IO)?;
        s.set_read_timeout(Some(io)).map_err(gone)?;
        s.set_write_timeout(Some(io)).map_err(gone)?;
        let mut h = format!("{method} {target} HTTP/1.1\r\nContent-Length: {}\r\nConnection: close\r\n", ct.len());
        for (k, v) in &req_headers {
            h.push_str(&format!("{k}: {v}\r\n"));
        }
        h.push_str("\r\n");
        s.write_all(h.as_bytes()).map_err(gone)?;
        s.write_all(&ct).map_err(gone)?;

        let max_ct = max_plain.saturating_add(AEAD_TAG_LEN);
        let head = read_http_head_bounded(&mut s, self.stop.until, IO, || self.stop.cancel.load(Ordering::Relaxed))
            .map_err(|e| map_http_err(e, max_ct))?;
        let status: u16 = head.first.split(' ').nth(1).and_then(|v| v.trim().parse().ok()).ok_or(Fail::Bad)?;

        if status == 426 {
            return Err(Fail::Incompatible);
        }
        // Never trust an unverified 401 as an authenticated "unpaired" signal: report a verification/
        // connection failure (`Fail::Bad`) without clearing the local key or prompting re-pairing!
        if status == 401 {
            return Err(Fail::Bad);
        }
        if head.headers.get("x-pocket-proto").map(String::as_str) != Some(PROTO_V2) {
            return Err(Fail::Bad);
        }
        let snonce = head.headers.get("x-pocket-snonce").cloned().unwrap_or_default();
        let issued_challenge = head.headers.get("x-pocket-challenge").cloned().unwrap_or_default();
        let resp_head_sig = head.headers.get("x-pocket-head-sig").cloned().unwrap_or_default();
        let expected_sig = sign_resp_head_v2(
            &self.peer.key,
            &self.peer.id,
            self.me,
            status,
            method,
            target,
            &cnonce,
            &snonce,
            &req_head_sig,
            &issued_challenge,
            head.content_length,
        );
        // Verify response header MAC BEFORE allocating response body buffer!
        if !eq_ct(resp_head_sig.as_bytes(), expected_sig.as_bytes()) {
            return Err(Fail::Bad);
        }
        let resp_ct = read_http_body_bounded(
            &mut s,
            head.leftover,
            head.content_length,
            max_ct,
            self.stop.until,
            IO,
            || self.stop.cancel.load(Ordering::Relaxed),
        )
        .map_err(|e| map_http_err(e, max_ct))?;
        let plain = open_resp_v2(
            &self.peer.key,
            &self.peer.id,
            self.me,
            status,
            method,
            target,
            &cnonce,
            &snonce,
            &req_head_sig,
            &issued_challenge,
            &resp_ct,
        )
        .ok_or(Fail::Bad)?;
        if status == 423 {
            return Err(Fail::BusyThere);
        }
        Ok((status, head.headers, plain))
    }
}

fn pct_encode(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

fn entry_query(e: &Entry) -> String {
    let marks: Vec<String> = e.marks.iter().map(ps::vv_str).collect();
    format!(
        "rel={}&vv={}&mtime={}&crc={}&marks={}",
        pct_encode(&e.rel),
        pct_encode(&ps::vv_str(&e.vv)),
        e.mtime,
        e.crc.map_or(String::new(), |c| format!("{c:08x}")),
        pct_encode(&marks.join(";"))
    )
}

fn random<const N: usize>() -> std::io::Result<[u8; N]> {
    let mut b = [0u8; N];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(b)
}

fn secs(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn now_secs() -> u64 {
    secs(SystemTime::now())
}

#[cfg(test)]
#[path = "pocket_sync_tests.rs"]
mod tests;
