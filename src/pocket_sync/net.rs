//! Pocket-to-Pocket sync, the connection: CPace-X25519 password-authenticated pairing with mutual
//! key confirmation, RFC 8439 ChaCha20-Poly1305 authenticated-encrypted transport with per-request
//! nonces and one-time mutation challenges, bounded HTTP framing, handle-relative (`DirFd`) path
//! confinement, 3-state save probing (never overwriting unreadable saves), verified backups, and
//! targeted single-game queries.

use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::ffi::OsStr;
use std::fmt;
use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde_json::{json, Value};

use super::crypto::{
    cpace_derive, cpace_generator, eq_ct, hex, open_req_v2, open_resp_v2,
    read_http_body_bounded, read_http_head_bounded, seal_req_v2, seal_resp_v2, sign_req_head_v2,
    sign_resp_head_v2, unhex, x25519, HttpReadError, AEAD_TAG_LEN, PROTO_V2, PROTO_VERSION,
};
use super::log::Log;
use super::{
    answered, conflict_found, conflict_name, has_rtc_sidecar, index, inspect_single_game, mark,
    offered, plan, received, rom_exists_for_rel, safe_rel, same, sha256_hex, vv_parse, vv_str,
    Action, CrcCache, Entry, Layout, Versions,
};
#[cfg(unix)]
use crate::fsutil::dirfd::{open_or_create_root, DirFd, EntryKind};

/// The service's TCP port.
pub const PORT: u16 = 47811;
/// The UDP port of "who is there?" on the Wi-Fi.
pub const DISCOVERY_PORT: u16 = 47812;
/// How long a pairing code is valid.
pub const PAIRING_VALID: Duration = Duration::from_secs(5 * 60);
/// Wrong codes before the code is thrown away.
pub const PAIRING_TRIES: u8 = 5;
/// Paired Pockets kept at most.
pub const MAX_PEERS: usize = 16;
/// Maximum unique handhelds accepted from a single discovery scan.
const MAX_DISCOVERED: usize = 32;
/// Maximum size of local `peers.json`.
const MAX_PEERS_FILE: u64 = 64 << 10;
/// Maximum size of local `device.json`.
const MAX_DEVICE_FILE: u64 = 8 << 10;
const IO_TIMEOUT: Duration = Duration::from_secs(20);
const CONN_DEADLINE: Duration = Duration::from_secs(30);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(4);
const DISCOVERY_ASK: &[u8] = b"pocket-sync 1 who";
/// At most this many saves per bundle (`/put-many`, `/get-many`), and about this many bytes when packing multiple files.
const MAX_BATCH: usize = 64;
const BATCH_BYTES: usize = 8 << 20;
/// Maximum raw save payload in one bundle: always large enough for any single valid save up to `MAX_SAVE`.
const MAX_BUNDLE_PAYLOAD: usize = if (super::MAX_SAVE as usize) > BATCH_BYTES {
    super::MAX_SAVE as usize
} else {
    BATCH_BYTES
};
/// Maximum encrypted bundle body for `/put-many` requests and `/get-many` / `/file` responses.
const MAX_BUNDLE_BODY: usize = MAX_BUNDLE_PAYLOAD + 256 * 1024 + AEAD_TAG_LEN;
const MAX_PAIR_BODY: usize = 4 * 1024;
const MAX_CTRL_BODY: usize = 64 * 1024;
const MAX_GET_BODY: usize = 64;
const MAX_CHALLENGES: usize = 64;
const CHALLENGE_TTL: Duration = Duration::from_secs(120);
const MAX_SEEN_NONCES: usize = 512;
const NONCE_TTL: Duration = Duration::from_secs(600);
const MAX_HANDSHAKES: usize = 8;
const HANDSHAKE_TTL: Duration = Duration::from_secs(30);

// ---------------------------------------------------------------------------------------------------------------
// This Pocket, the paired ones, pairing.

/// This Pocket: a random id (made once, `<data>/pocket-sync/device.json`) and the name other Pockets show.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Me {
    pub id: String,
    pub name: String,
}

impl Me {
    /// The id made on the first call; `name` replaces the stored one when given.
    pub fn load_or_new(dir: &Path, name: Option<&str>) -> io::Result<Me> {
        let old: Option<Me> = read_local_bounded(dir, "device.json", MAX_DEVICE_FILE)
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
            .and_then(|v| {
                let id = v["id"].as_str()?.to_string();
                super::valid_id(&id).then(|| Me { id, name: v["name"].as_str().unwrap_or("Pocket").to_string() })
            });
        let me = match (old, name) {
            (Some(m), None) => return Ok(m),
            (Some(m), Some(n)) if m.name == n => return Ok(m),
            (Some(m), Some(n)) => Me { id: m.id, name: clean_name(n) },
            (None, n) => Me { id: hex(&random::<8>()?).to_uppercase(), name: clean_name(n.unwrap_or("Pocket")) },
        };
        let bytes = json!({"id": me.id, "name": me.name}).to_string();
        write_local_atomic(dir, "device.json", bytes.as_bytes(), 0o644)?;
        Ok(me)
    }
}

fn read_local_bounded(dir: &Path, name: &str, max_bytes: u64) -> io::Result<Vec<u8>> {
    #[cfg(unix)]
    {
        let dfd = DirFd::open_root_allow_mount(dir)?;
        dfd.read_file_bounded(OsStr::new(name), max_bytes)
    }
    #[cfg(not(unix))]
    {
        let b = std::fs::read(dir.join(name))?;
        if b.len() as u64 > max_bytes {
            return Err(io::Error::new(io::ErrorKind::InvalidData, "file too large"));
        }
        Ok(b)
    }
}

fn write_local_atomic(dir: &Path, name: &str, bytes: &[u8], mode: u32) -> io::Result<()> {
    #[cfg(unix)]
    {
        let (dfd, created) = open_or_create_root(dir)?;
        dfd.write_atomic_checked(OsStr::new(name), bytes, mode, false, false, &created)?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = mode;
        crate::fsutil::write_atomic(&dir.join(name), bytes)
    }
}

/// A name from another Pocket is data: printable, at most 40 characters.
fn clean_name(n: &str) -> String {
    let n: String = n.chars().filter(|c| !c.is_control()).take(40).collect();
    if n.trim().is_empty() { "Pocket".to_string() } else { n.trim().to_string() }
}

/// A paired Pocket. Its shared secret key is redacted in `Debug` output.
#[derive(Clone, PartialEq, Eq)]
pub struct Peer {
    pub id: String,
    pub name: String,
    /// Where it answered last (`ip:port`).
    pub addr: String,
    pub key: [u8; 32],
    /// Protocol version used when pairing (`1` for legacy plaintext pairing, `2` for CPace v2).
    pub proto: u8,
}

impl Peer {
    /// True only for keys derived via CPace v2 pairing (`proto >= PROTO_VERSION`).
    pub fn is_v2(&self) -> bool {
        self.proto >= PROTO_VERSION
    }
}

impl fmt::Debug for Peer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Peer")
            .field("id", &self.id)
            .field("name", &self.name)
            .field("addr", &self.addr)
            .field("key", &"[redacted]")
            .field("proto", &self.proto)
            .finish()
    }
}

/// The paired Pockets (`<data>/pocket-sync/peers.json`, created exclusively with mode 0600).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Peers(pub Vec<Peer>);

impl Peers {
    pub fn load(dir: &Path) -> Peers {
        let v: Value = read_local_bounded(dir, "peers.json", MAX_PEERS_FILE)
            .ok()
            .and_then(|b| serde_json::from_slice(&b).ok())
            .unwrap_or_default();
        let list = v["peers"]
            .as_array()
            .map(|a| {
                a.iter()
                    .take(MAX_PEERS)
                    .filter_map(|p| {
                        let id = p["id"].as_str()?.to_string();
                        let key = unhex(p["key"].as_str()?).and_then(|k| <[u8; 32]>::try_from(k).ok())?;
                        // Legacy peers.json files without `"v"` come from v1 plaintext pairing and
                        // must be re-paired under CPace v2 before syncing (without deleting user data).
                        let proto = p["v"]
                            .as_u64()
                            .and_then(|n| u8::try_from(n).ok())
                            .unwrap_or(1);
                        super::valid_id(&id).then(|| Peer {
                            id,
                            name: clean_name(p["name"].as_str().unwrap_or("")),
                            addr: p["addr"].as_str().unwrap_or("").to_string(),
                            key,
                            proto,
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        Peers(list)
    }

    pub fn save(&self, dir: &Path) -> io::Result<()> {
        let list: Vec<Value> = self
            .0
            .iter()
            .map(|p| json!({"id": p.id, "name": p.name, "addr": p.addr, "key": hex(&p.key), "v": p.proto}))
            .collect();
        let bytes = json!({"peers": list}).to_string();
        // Created exclusively with mode 0o600 from the first openat(2) call (never 0o644 + chmod).
        write_local_atomic(dir, "peers.json", bytes.as_bytes(), 0o600)
    }

    pub fn get(&self, id: &str) -> Option<&Peer> {
        self.0.iter().find(|p| p.id == id)
    }

    /// Adds or replaces a Pocket (paired again: a new key). Over [`MAX_PEERS`], the oldest goes.
    pub fn put(&mut self, p: Peer) {
        self.0.retain(|q| q.id != p.id);
        self.0.push(p);
        if self.0.len() > MAX_PEERS {
            self.0.remove(0);
        }
    }

    /// "Forget this Pocket": its key is gone, its requests are refused from now on.
    pub fn forget(&mut self, id: &str) {
        self.0.retain(|p| p.id != id);
    }
}

/// The code on this Pocket's screen.
#[derive(Clone, Debug)]
pub struct Pairing {
    pub code: String,
    pub until: Instant,
    pub tries_left: u8,
}

impl Pairing {
    /// A new code: six digits, uniform (rejection sampling over the kernel's random bytes).
    pub fn new() -> io::Result<Pairing> {
        let code = loop {
            let v = u32::from_le_bytes(random::<4>()?);
            if v < 4_294_000_000 {
                break format!("{:06}", v % 1_000_000);
            }
        };
        Ok(Pairing { code, until: Instant::now() + PAIRING_VALID, tries_left: PAIRING_TRIES })
    }

    pub fn expired(&self, now: Instant) -> bool {
        now >= self.until || self.tries_left == 0
    }
}

struct PendingPair {
    client_id: String,
    client_name: String,
    client_addr: SocketAddr,
    code_sha: String,
    cnonce: [u8; 16],
    snonce: [u8; 16],
    yb_scalar: [u8; 32],
    yb_pub: [u8; 32],
    created: Instant,
}

// ---------------------------------------------------------------------------------------------------------------
// Three-state save probe (never conflate an unreadable save with a missing save!).

enum SaveProbe {
    Missing,
    Present { sha: String, bytes: Vec<u8>, mtime: u64 },
    Unreadable(io::Error),
}

// ---------------------------------------------------------------------------------------------------------------
// The saves of this Pocket, guarded: the service and a sync started here share one record.

/// This Pocket's side of sync: where the saves are, its record, its CRC cache (`<data>/pocket-sync/`).
pub struct Store {
    pub dir: PathBuf,
    pub layout: Layout,
    pub me: Me,
    lock: Mutex<()>,
    log_lock: Mutex<()>,
    received: Mutex<Vec<(String, Vec<String>)>>,
    on_received: Mutex<Option<Box<dyn Fn() + Send>>>,
    restore_blocked: AtomicBool,
    stopped: AtomicBool,
    owned_elsewhere: Mutex<Owned>,
    #[cfg(test)]
    pub(super) owned_step: Mutex<Option<OwnedHook>>,
    /// Called after each save read for another Pocket, before the next one and before the answer.
    #[cfg(test)]
    pub(super) read_step: Mutex<Option<ReadHook>>,
    /// Called with the request's path once it was let in, before anything is looked up for its answer.
    #[cfg(test)]
    pub(super) ask_step: Mutex<Option<ReadHook>>,
}

/// The games another owner keeps (RomM save sync), and which list says so. The lists are numbered in the order they
/// begin; the store is open while the newest one is the one applied. All of it under one lock: a list that ends late
/// can neither put its games in nor open the store once a newer one has begun.
#[derive(Default)]
struct Owned {
    keys: HashSet<String>,
    newest: u64,
    applied: u64,
}

/// Where a test holds a list up, both with the lock held.
#[cfg(test)]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum OwnedStep {
    /// `await_owned`: the new list has its number.
    Begun,
    /// `set_owned_if_newest`: the list is the newest, its games are not in yet.
    Checked,
}

#[cfg(test)]
pub(super) type OwnedHook = Arc<dyn Fn(OwnedStep) + Send + Sync>;

#[cfg(test)]
pub(super) type ReadHook = Arc<dyn Fn(&str) + Send + Sync>;

pub fn owned_keys<'a>(layout: &Layout, games: impl Iterator<Item = &'a Path>) -> HashSet<String> {
    let roots: Vec<PathBuf> = match layout.keyed() {
        Some(k) => k.roots.clone(),
        None => vec![layout.roms.clone()],
    };
    games
        .filter_map(|g| roots.iter().find_map(|r| g.strip_prefix(r).ok()).and_then(|rel| rel.to_str()).map(owned_key))
        .collect()
}

pub fn owned_key(rel: &str) -> String {
    let no_ext = match rel.rsplit_once('.') {
        Some((stem, ext)) if !ext.contains('/') => stem,
        _ => rel,
    };
    no_ext.to_lowercase()
}

impl Store {
    pub fn new(dir: PathBuf, layout: Layout, me: Me) -> Store {
        Store {
            dir,
            layout,
            me,
            lock: Mutex::new(()),
            log_lock: Mutex::new(()),
            received: Mutex::new(Vec::new()),
            on_received: Mutex::new(None),
            restore_blocked: AtomicBool::new(false),
            stopped: AtomicBool::new(false),
            owned_elsewhere: Mutex::new(Owned::default()),
            #[cfg(test)]
            owned_step: Mutex::new(None),
            #[cfg(test)]
            read_step: Mutex::new(None),
            #[cfg(test)]
            ask_step: Mutex::new(None),
        }
    }

    fn owned(&self) -> std::sync::MutexGuard<'_, Owned> {
        self.owned_elsewhere.lock().unwrap_or_else(|e| e.into_inner())
    }

    #[cfg(test)]
    fn at_owned_step(&self, step: OwnedStep) {
        let hook = self.owned_step.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(hook) = hook {
            hook(step);
        }
    }

    #[cfg(test)]
    fn at_ask_step(&self, path: &str) {
        let hook = self.ask_step.lock().unwrap_or_else(|e| e.into_inner()).clone();
        if let Some(hook) = hook {
            hook(path);
        }
    }

    /// The games another owner keeps, all at once (tests).
    #[cfg(test)]
    pub(super) fn set_owned_elsewhere(&self, keys: HashSet<String>) {
        let list = self.await_owned();
        assert!(self.set_owned_if_newest(list, keys));
    }

    /// A newer list of the games another owner keeps begins: from this step on nothing goes to or comes from another
    /// Pocket until that list is in (`set_owned_if_newest`). Returns its number.
    pub fn await_owned(&self) -> u64 {
        let mut owned = self.owned();
        owned.newest += 1;
        #[cfg(test)]
        self.at_owned_step(OwnedStep::Begun);
        owned.newest
    }

    /// Puts `keys` in and opens the store when `list` is still the newest. False: a newer one has begun, nothing changed.
    pub fn set_owned_if_newest(&self, list: u64, keys: HashSet<String>) -> bool {
        let old = {
            let mut owned = self.owned();
            if owned.newest != list {
                return false;
            }
            #[cfg(test)]
            self.at_owned_step(OwnedStep::Checked);
            owned.applied = list;
            std::mem::replace(&mut owned.keys, keys)
        };
        // Up to 50 000 names: freed without the lock.
        drop(old);
        true
    }

    /// The newest list is not in yet: nothing moves.
    pub fn owned_waiting(&self) -> bool {
        let owned = self.owned();
        owned.applied != owned.newest
    }

    /// The newest list's number: a different one after a sync means that the list changed under it.
    pub fn owned_list(&self) -> u64 {
        self.owned().newest
    }

    fn owned_by_another(&self, rel: &str) -> bool {
        let owned = self.owned();
        !owned.keys.is_empty() && owned.keys.contains(&owned_key(rel))
    }

    /// Nothing may go to or come from another Pocket now: a restore is unfinished, Pocket Sync is off, or the games
    /// another owner keeps are not known yet.
    fn sync_blocked(&self) -> bool {
        self.restore_blocked.load(Ordering::Acquire) || self.stopped.load(Ordering::Acquire) || self.owned_waiting()
    }

    /// Open since `list` (`owned_list`) was the newest: what was read meanwhile may still go to another Pocket. False
    /// also when a newer list is in already: the reads before it went by the older one.
    fn open_since(&self, list: u64) -> bool {
        !self.sync_blocked() && self.owned_list() == list
    }

    /// Reads a save to answer another Pocket; None: closed since `list`, nothing read so far may go out.
    fn probe_for_peer(&self, rel: &str, list: u64) -> Option<SaveProbe> {
        if !self.open_since(list) {
            return None;
        }
        let probe = self.probe_save(rel);
        #[cfg(test)]
        {
            let hook = self.read_step.lock().unwrap_or_else(|e| e.into_inner()).clone();
            if let Some(hook) = hook {
                hook(rel);
            }
        }
        self.open_since(list).then_some(probe)
    }

    pub fn log(&self) -> Log {
        let _g = self.log_lock.lock().unwrap_or_else(|e| e.into_inner());
        Log::load(&self.dir)
    }

    pub fn note(&self, f: impl FnOnce(&mut Log)) {
        let _g = self.log_lock.lock().unwrap_or_else(|e| e.into_inner());
        let mut log = Log::load(&self.dir);
        f(&mut log);
        let _ = log.save(&self.dir);
    }

    fn note_received(&self, peer: &str, rels: Vec<String>) {
        if rels.is_empty() {
            return;
        }
        self.note(|l| l.received(peer, now_secs(), &rels));
        self.received.lock().unwrap_or_else(|e| e.into_inner()).push((peer.to_string(), rels));
        if let Some(f) = self.on_received.lock().unwrap_or_else(|e| e.into_inner()).as_ref() {
            f();
        }
    }

    pub fn on_received(&self, f: Box<dyn Fn() + Send>) {
        *self.on_received.lock().unwrap_or_else(|e| e.into_inner()) = Some(f);
    }

    pub fn take_received(&self) -> Vec<(String, Vec<String>)> {
        std::mem::take(&mut *self.received.lock().unwrap_or_else(|e| e.into_inner()))
    }

    /// Read-modify-write of the record under both in-process mutex and cooperative `flock`.
    fn versions<T>(&self, f: impl FnOnce(&mut Versions) -> T) -> Option<T> {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        #[cfg(unix)]
        let _flock = open_or_create_root(&self.dir)
            .ok()
            .and_then(|(d, _)| d.flock_exclusive(OsStr::new(".sync.lock")).ok());
        let path = self.dir.join("versions.json");
        let salt = random::<2>().map(|b| hex(&b).to_uppercase()).unwrap_or_default();
        let mut v = Versions::open(&path, &self.me.id, &salt).ok()?;
        let before = v.clone();
        let out = f(&mut v);
        if v != before {
            if let Err(e) = v.save(&path) {
                eprintln!("pocket-sync: record not written: {e}");
            }
        }
        Some(out)
    }

    /// The CRC cache of the game files (`crc-cache.json`), for a batch of saves to share (`keep_crcs` after).
    fn crcs(&self) -> CrcCache {
        CrcCache::load(&self.dir.join("crc-cache.json"))
    }

    /// Reconcile overlapping index, PUT and pull snapshots under one lock. A stale
    /// snapshot cannot reintroduce a replaced game because pruning checks the live path.
    fn keep_crcs(&self, crcs: &CrcCache) {
        let path = self.dir.join("crc-cache.json");
        let Ok(lock) = std::fs::OpenOptions::new().create(true).truncate(false).write(true)
            .open(self.dir.join("crc-cache.lock")) else { return };
        if lock.lock().is_err() { return; }
        let current = CrcCache::load(&path);
        let mut merged = current.clone();
        merged.0.extend(crcs.0.clone());
        merged.prune();
        if merged != current {
            let _ = merged.save(&path);
        }
    }

    /// This Pocket's index, distinguishing a record-open failure (`None`) from an empty library.
    fn index_checked(&self) -> Option<Vec<Entry>> {
        let mut crcs = self.crcs();
        let out = self.versions(|v| {
            if self.sync_blocked() {
                return Vec::new();
            }
            let mut out = index(&self.me.id, &self.layout, v, &mut crcs);
            out.retain(|e| !self.owned_by_another(&e.rel));
            out
        })?;
        self.keep_crcs(&crcs);
        Some(out)
    }

    /// This Pocket's index, its record brought up to date (`pocket_sync::index`).
    pub fn index(&self) -> Vec<Entry> {
        self.index_checked().unwrap_or_default()
    }

    /// The file of a save here (`Layout::file`), strictly verified against `safe_rel`.
    pub fn path(&self, rel: &str) -> Option<PathBuf> {
        safe_rel(rel)?;
        if self.owned_by_another(rel) {
            return None;
        }
        self.layout.file(rel)
    }

    /// Probes a save via handle-relative `DirFd` (`O_NOFOLLOW`, `S_ISREG`, bounded read), strictly
    /// distinguishing `Missing`, `Present`, and `Unreadable` so an existing unreadable save is
    /// NEVER overwritten without a backup.
    fn probe_save(&self, rel: &str) -> SaveProbe {
        if safe_rel(rel).is_none() || self.owned_by_another(rel) {
            return SaveProbe::Unreadable(io::Error::new(io::ErrorKind::InvalidInput, "invalid save path"));
        }
        let Some((root, parent_rel, fname)) = self.layout.save_anchor(rel) else {
            return SaveProbe::Unreadable(io::Error::new(io::ErrorKind::NotFound, "no save anchor"));
        };
        #[cfg(unix)]
        {
            let root_fd = match DirFd::open_root_allow_mount(&root) {
                Ok(d) => d,
                Err(e) if e.kind() == io::ErrorKind::NotFound => return SaveProbe::Missing,
                Err(e) => return SaveProbe::Unreadable(e),
            };
            let dir_fd = match root_fd.open_rel_dir(&parent_rel) {
                Ok(d) => d,
                Err(e) if e.kind() == io::ErrorKind::NotFound => return SaveProbe::Missing,
                Err(e) => return SaveProbe::Unreadable(e),
            };
            let fname_os = OsStr::new(&fname);
            match dir_fd.stat_entry(fname_os) {
                Err(e) if e.kind() == io::ErrorKind::NotFound => return SaveProbe::Missing,
                Err(e) => return SaveProbe::Unreadable(e),
                Ok(_) => {}
            }
            let (file, fid) = match dir_fd.open_file_read(fname_os) {
                Ok(v) => v,
                Err(e) => return SaveProbe::Unreadable(e),
            };
            if fid.size > super::MAX_SAVE {
                return SaveProbe::Unreadable(io::Error::new(io::ErrorKind::InvalidData, "save exceeds limit"));
            }
            let mut bytes = Vec::with_capacity(fid.size as usize);
            if let Err(e) = file.take(super::MAX_SAVE + 1).read_to_end(&mut bytes) {
                return SaveProbe::Unreadable(e);
            }
            if bytes.len() as u64 > super::MAX_SAVE {
                return SaveProbe::Unreadable(io::Error::new(io::ErrorKind::InvalidData, "save grew past limit"));
            }
            SaveProbe::Present { sha: sha256_hex(&bytes), bytes, mtime: fid.mtime_sec.max(0) as u64 }
        }
        #[cfg(not(unix))]
        {
            let Some(p) = self.path(rel) else {
                return SaveProbe::Unreadable(io::Error::new(io::ErrorKind::NotFound, "no path"));
            };
            match std::fs::read(&p) {
                Ok(bytes) if bytes.len() as u64 <= super::MAX_SAVE => {
                    let mtime = std::fs::metadata(&p)
                        .ok()
                        .and_then(|m| m.modified().ok())
                        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
                        .map_or(0, |d| d.as_secs());
                    SaveProbe::Present { sha: sha256_hex(&bytes), bytes, mtime }
                }
                Ok(_) => SaveProbe::Unreadable(io::Error::new(io::ErrorKind::InvalidData, "too large")),
                Err(e) if e.kind() == io::ErrorKind::NotFound => SaveProbe::Missing,
                Err(e) => SaveProbe::Unreadable(e),
            }
        }
    }

    /// The data folder whose `locks/` holds game locks for this Pocket (`POCKETUI_DATA` when set, `<data>` when `dir`
    /// is `<data>/pocket-sync`, or `dir` itself for standalone stores outside the app's data folder).
    fn lock_data_dir(&self) -> PathBuf {
        #[cfg(test)]
        {
            crate::moments::outside::data_dir()
        }
        #[cfg(not(test))]
        {
            if let Some(d) = std::env::var_os("POCKETUI_DATA") {
                return PathBuf::from(d);
            }
            if self.dir.file_name().is_some_and(|n| n == "pocket-sync") {
                if let Some(parent) = self.dir.parent() {
                    return parent.to_path_buf();
                }
            }
            self.dir.clone()
        }
    }

    /// The lock of the game that `rel` is a save of: from before it is compared until its record is written, no player, no
    /// import and no other writer has it. None: somebody does, and nothing may come in now.
    fn hold_game(&self, rel: &str) -> Option<crate::save_copy::GameLock> {
        use crate::moments::outside;
        let base = self.layout.states_base(rel)?;
        match outside::lock_soon(&self.lock_data_dir(), &base) {
            Ok(lock) => lock,
            Err(e) => {
                eprintln!("pocket sync: {rel} is not free: {e}");
                None
            }
        }
    }

    fn sha_now(&self, rel: &str) -> Option<String> {
        match self.probe_save(rel) {
            SaveProbe::Present { sha, .. } => Some(sha),
            _ => None,
        }
    }

    /// Writes a brand-new save atomically via `RENAME_NOREPLACE` anchored to `DirFd` (never
    /// replacing an existing or concurrently created file, never following symlinks).
    fn write_new_no_replace(&self, rel: &str, bytes: &[u8], mtime: u64) -> io::Result<bool> {
        if self.sync_blocked() {
            return Err(io::Error::other("save-history restore pending"));
        }
        if safe_rel(rel).is_none() || self.owned_by_another(rel) {
            return Err(io::Error::other("not a save path"));
        }
        let (root, parent_rel, fname) = self.layout.save_anchor(rel).ok_or_else(|| io::Error::other("not a save path"))?;
        #[cfg(unix)]
        {
            let (root_fd, root_created) = open_or_create_root(&root)?;
            let (dir_fd, mut created) = root_fd.ensure_rel_dir(&parent_rel)?;
            created.splice(0..0, root_created);
            // Refuse case-variant collision before publish.
            if dir_fd.find_entry_ci(OsStr::new(&fname))?.is_some() {
                return Ok(false);
            }
            let placed = dir_fd.write_atomic_checked(OsStr::new(&fname), bytes, 0o644, true, true, &created)?;
            if placed {
                if let Some(dest) = self.path(rel) {
                    set_mtime(&dest, mtime);
                }
            }
            Ok(placed)
        }
        #[cfg(not(unix))]
        {
            let dest = self.path(rel).ok_or_else(|| io::Error::other("not a save path"))?;
            crate::fsutil::write_atomic(&dest, bytes)?;
            set_mtime(&dest, mtime);
            Ok(true)
        }
    }

    /// Replaces an existing save ONLY AFTER writing a verified, durably synced backup of
    /// `old_bytes` (including syncing all newly created backup ancestor directories!).
    fn replace_with_verified_backup(&self, rel: &str, old_bytes: &[u8], new_bytes: &[u8], mtime: u64) -> io::Result<()> {
        if self.sync_blocked() {
            return Err(io::Error::other("save-history restore pending"));
        }
        if safe_rel(rel).is_none() || self.owned_by_another(rel) {
            return Err(io::Error::other("not a save path"));
        }
        // 1. Durable, read-back verified backup FIRST (anchored to backups root via DirFd!).
        self.write_backup_verified(rel, old_bytes)?;

        // 2. Replace destination via DirFd with read-back verify + checked directory sync!
        let (root, parent_rel, fname) = self.layout.save_anchor(rel).ok_or_else(|| io::Error::other("not a save path"))?;
        #[cfg(unix)]
        {
            let (root_fd, root_created) = open_or_create_root(&root)?;
            let (dir_fd, mut created) = root_fd.ensure_rel_dir(&parent_rel)?;
            created.splice(0..0, root_created);
            dir_fd.write_atomic_checked(OsStr::new(&fname), new_bytes, 0o644, false, true, &created)?;
            if let Some(dest) = self.path(rel) {
                set_mtime(&dest, mtime);
            }
            Ok(())
        }
        #[cfg(not(unix))]
        {
            let dest = self.path(rel).ok_or_else(|| io::Error::other("not a save path"))?;
            crate::fsutil::write_atomic(&dest, new_bytes)?;
            set_mtime(&dest, mtime);
            Ok(())
        }
    }

    #[cfg(test)]
    fn replace(&self, rel: &str, bytes: &[u8], mtime: u64) -> io::Result<()> {
        match self.probe_save(rel) {
            SaveProbe::Missing => {
                if self.write_new_no_replace(rel, bytes, mtime)? {
                    Ok(())
                } else {
                    Err(io::Error::new(io::ErrorKind::AlreadyExists, "appeared concurrently"))
                }
            }
            SaveProbe::Present { bytes: old, .. } => self.replace_with_verified_backup(rel, &old, bytes, mtime),
            SaveProbe::Unreadable(e) => Err(e),
        }
    }

    fn write_backup_verified(&self, rel: &str, bytes: &[u8]) -> io::Result<()> {
        let backups_root = self.layout.backups();
        let (y, m, d) = crate::civil_date::civil((now() / 86_400) as i64);
        let day_rel = PathBuf::from(format!("{y:04}-{m:02}-{d:02}"));
        let rel_path = safe_rel(rel).ok_or_else(|| io::Error::other("not a save path"))?;
        let parent_sub = rel_path.parent().unwrap_or_else(|| Path::new(""));
        let full_sub = day_rel.join(parent_sub);
        let base_name = rel_path.file_name().and_then(|n| n.to_str()).ok_or_else(|| io::Error::other("invalid backup name"))?;
        let (stem, ext) = base_name.rsplit_once('.').map_or((base_name, String::new()), |(s, e)| (s, format!(".{e}")));

        #[cfg(unix)]
        {
            let (root_fd, root_created) = open_or_create_root(&backups_root)?;
            let (dir_fd, mut created) = root_fd.ensure_rel_dir(&full_sub)?;
            created.splice(0..0, root_created);
            for n in 1..256usize {
                let cand = if n == 1 { base_name.to_string() } else { format!("{stem} ({n}){ext}") };
                if dir_fd.write_atomic_checked(OsStr::new(&cand), bytes, 0o644, true, true, &created)? {
                    return Ok(());
                }
            }
            Err(io::Error::new(io::ErrorKind::AlreadyExists, "no free backup name"))
        }
        #[cfg(not(unix))]
        {
            let b = unique(self.backup_dir().join(rel));
            crate::fsutil::write_atomic(&b, bytes)
        }
    }

    /// `<roms>/sync-backups/<YYYY-MM-DD>` (UTC; Android: the app's own folder).
    pub fn backup_dir(&self) -> PathBuf {
        let (y, m, d) = crate::civil_date::civil((now() / 86_400) as i64);
        self.layout.backups().join(format!("{y:04}-{m:02}-{d:02}"))
    }

    /// The `.sync-conflict-` copies beside a save, with their hashes (via `DirFd`, no symlinks).
    fn copies(&self, rel: &str) -> Vec<(PathBuf, String)> {
        if safe_rel(rel).is_none() || self.owned_by_another(rel) {
            return Vec::new();
        }
        let Some((root, parent_rel, fname)) = self.layout.save_anchor(rel) else { return Vec::new() };
        let (stem, ext) = fname.rsplit_once('.').map_or((fname.as_str(), String::new()), |(s, e)| (s, format!(".{e}")));
        let start = format!("{stem}.sync-conflict-");
        #[cfg(unix)]
        {
            let Ok(root_fd) = DirFd::open_root_allow_mount(&root) else { return Vec::new() };
            let Ok(dir_fd) = root_fd.open_rel_dir(&parent_rel) else { return Vec::new() };
            let Ok(entries) = dir_fd.read_entries() else { return Vec::new() };
            let base_dir = root.join(&parent_rel);
            let mut out: Vec<(PathBuf, String)> = entries
                .into_iter()
                .filter(|e| e.kind == EntryKind::File && e.size <= super::MAX_SAVE)
                .filter_map(|e| {
                    let n = e.name.to_str()?;
                    (n.starts_with(&start) && n.ends_with(&ext)).then(|| e.name.clone())
                })
                .filter_map(|n| {
                    let b = dir_fd.read_file_bounded(&n, super::MAX_SAVE).ok()?;
                    Some((base_dir.join(&n), sha256_hex(&b)))
                })
                .collect();
            out.sort();
            out
        }
        #[cfg(not(unix))]
        {
            let Some(p) = self.path(rel) else { return Vec::new() };
            let Some(dir) = p.parent() else { return Vec::new() };
            let mut out: Vec<(PathBuf, String)> = std::fs::read_dir(dir)
                .into_iter()
                .flatten()
                .flatten()
                .filter_map(|e| {
                    let n = e.file_name().to_str()?.to_string();
                    (n.starts_with(&start) && n.ends_with(&ext)).then(|| e.path())
                })
                .filter_map(|p| std::fs::read(&p).ok().map(|b| (p, sha256_hex(&b))))
                .collect();
            out.sort();
            out
        }
    }

    fn add_copy(&self, rel: &str, bytes: &[u8], mtime: u64, from: &str) -> io::Result<()> {
        if self.sync_blocked() {
            return Err(io::Error::other("save-history restore pending"));
        }
        if safe_rel(rel).is_none() || self.owned_by_another(rel) {
            return Err(io::Error::other("not a save path"));
        }
        let sha = sha256_hex(bytes);
        if self.copies(rel).iter().any(|(_, s)| *s == sha) {
            return Ok(());
        }
        let name = conflict_name(rel, mtime, from);
        let cname = Path::new(&name).file_name().and_then(|n| n.to_str()).ok_or_else(|| io::Error::other("not a save path"))?;
        let (root, parent_rel, _) = self.layout.save_anchor(rel).ok_or_else(|| io::Error::other("not a save path"))?;
        #[cfg(unix)]
        {
            let (root_fd, root_created) = open_or_create_root(&root)?;
            let (dir_fd, mut created) = root_fd.ensure_rel_dir(&parent_rel)?;
            created.splice(0..0, root_created);
            let (stem, ext) = cname.rsplit_once('.').map_or((cname, String::new()), |(s, e)| (s, format!(".{e}")));
            for n in 1..64usize {
                let cand = if n == 1 { cname.to_string() } else { format!("{stem} ({n}){ext}") };
                if dir_fd.write_atomic_checked(OsStr::new(&cand), bytes, 0o644, true, false, &created)? {
                    return Ok(());
                }
            }
            Err(io::Error::new(io::ErrorKind::AlreadyExists, "no free conflict copy name"))
        }
        #[cfg(not(unix))]
        {
            let dir = self.layout.dir_of(rel).ok_or_else(|| io::Error::other("not a save path"))?;
            let dest = dir.join(cname);
            crate::fsutil::write_atomic(&unique(dest), bytes)
        }
    }

    fn clear_copies(&self, rel: &str) {
        // Kept for the next time when the game is in use: the copies hurt nobody.
        let copies = self.copies(rel);
        let Some(_game) = copies.first().and_then(|_| self.hold_game(rel)) else { return };
        for (p, _) in copies {
            if let Some(name) = p.file_name() {
                if let Ok(bytes) = std::fs::read(&p) {
                    let sub = Path::new(rel).parent().unwrap_or(Path::new(""));
                    let b = unique(self.backup_dir().join(sub).join(name));
                    if let Some(d) = b.parent() {
                        let _ = std::fs::create_dir_all(d);
                    }
                    if std::fs::rename(&p, &b).is_err() && crate::fsutil::write_atomic(&b, &bytes).is_ok() {
                        let _ = std::fs::remove_file(&p);
                    }
                }
            }
        }
    }

    pub fn chose(&self, rel: &str) {
        if let Some(sha) = self.sha_now(rel) {
            self.versions(|v| {
                let writer = v.writer(&self.me.id).to_string();
                if let Some(r) = v.0.get_mut(rel) {
                    super::chose(r, &sha, &writer);
                }
            });
        }
    }

    pub fn set_restore_blocked(&self, blocked: bool) {
        self.restore_blocked.store(blocked, Ordering::Release);
    }

    pub fn set_stopped(&self, stopped: bool) {
        self.stopped.store(stopped, Ordering::Release);
    }

    pub fn run_under_lock<T, E>(
        &self,
        journal_pending: impl FnOnce() -> bool,
        restore: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let outcome = restore();
        match outcome {
            Ok(result) => {
                self.restore_blocked.store(journal_pending(), Ordering::Release);
                Ok(result)
            }
            Err(e) => {
                if journal_pending() {
                    self.restore_blocked.store(true, Ordering::Release);
                }
                Err(e)
            }
        }
    }

    pub fn run_local_restore<T, E>(
        &self,
        paths: &[&Path],
        open_conflict: impl FnOnce() -> E,
        record_err: impl Fn(String) -> E,
        journal_pending: impl FnOnce() -> bool,
        restore: impl FnOnce(&mut dyn FnMut() -> Result<(), String>) -> Result<T, E>,
    ) -> Result<T, E> {
        let _g = self.lock.lock().unwrap_or_else(|e| e.into_inner());
        let vpath = self.dir.join("versions.json");
        let salt = random::<2>().map(|b| hex(&b).to_uppercase()).unwrap_or_default();
        let (mut v, origin) = match Versions::load(&vpath) {
            Ok(loaded) => loaded,
            Err(e) => {
                if journal_pending() {
                    self.restore_blocked.store(true, Ordering::Release);
                }
                return Err(record_err(format!("pocket-sync record unreadable: {e:?}")));
            }
        };
        if origin == super::Origin::Started {
            if vpath.exists() {
                if journal_pending() {
                    self.restore_blocked.store(true, Ordering::Release);
                }
                return Err(record_err("pocket-sync record damaged".into()));
            }
            v.1 = super::new_writer(&self.me.id, &salt);
        } else {
            let src = if origin == super::Origin::Restored { crate::fsutil::backup_path(&vpath) } else { vpath.clone() };
            let raw_count = std::fs::read(&src)
                .ok()
                .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
                .and_then(|val| val["saves"].as_object().map(|m| m.len()));
            if raw_count != Some(v.0.len()) {
                if journal_pending() {
                    self.restore_blocked.store(true, Ordering::Release);
                }
                return Err(record_err("pocket-sync record damaged".into()));
            }
        }
        let has_asking = paths.iter().any(|p| {
            let Some(rel) = self.layout.rel_of(p) else { return false };
            matching_version_keys(self, &v, p, &rel)
                .into_iter()
                .any(|k| v.0.get(&k).is_some_and(|r| r.asking.is_some()))
        });
        if has_asking {
            if journal_pending() {
                self.restore_blocked.store(true, Ordering::Release);
            }
            return Err(open_conflict());
        }
        let writer = v.writer(&self.me.id).to_string();
        let mut committed_in_hook = false;
        let outcome = {
            let mut commit_versions = || -> Result<(), String> {
                let mut next = v.clone();
                bookkeep_restore_paths(self, &mut next, &writer, paths, true)?;
                if next != v {
                    next.save(&vpath).map_err(|e| format!("pocket-sync record not saved: {e}"))?;
                    v = next;
                }
                committed_in_hook = true;
                Ok(())
            };
            restore(&mut commit_versions)
        };
        match outcome {
            Ok(result) => {
                if !committed_in_hook {
                    let mut next = v.clone();
                    bookkeep_restore_paths(self, &mut next, &writer, paths, false).map_err(&record_err)?;
                    if next != v {
                        next.save(&vpath).map_err(|e| record_err(format!("pocket-sync record not saved: {e}")))?;
                    }
                }
                self.restore_blocked.store(journal_pending(), Ordering::Release);
                Ok(result)
            }
            Err(e) => {
                if !committed_in_hook {
                    let mut next = v.clone();
                    if bookkeep_restore_paths(self, &mut next, &writer, paths, false).is_ok() && next != v {
                        let _ = next.save(&vpath);
                    }
                }
                if journal_pending() {
                    self.restore_blocked.store(true, Ordering::Release);
                }
                Err(e)
            }
        }
    }
}

fn same_file_identity(a: &Path, b: &Path) -> bool {
    if a == b {
        return true;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        if let (Ok(ma), Ok(mb)) = (std::fs::symlink_metadata(a), std::fs::symlink_metadata(b)) {
            return ma.is_file() && mb.is_file() && ma.dev() == mb.dev() && ma.ino() == mb.ino();
        }
    }
    false
}

fn name_case_eq(a: &Path, b: &Path) -> bool {
    match (a.file_name().and_then(|n| n.to_str()), b.file_name().and_then(|n| n.to_str())) {
        (Some(sa), Some(sb)) => {
            sa.eq_ignore_ascii_case(sb) || sa.to_uppercase() == sb.to_uppercase() || sa.to_lowercase() == sb.to_lowercase()
        }
        _ => false,
    }
}

fn matching_version_keys(store: &Store, v: &Versions, target: &Path, rel: &str) -> Vec<String> {
    let parent = target.parent();
    let ci = parent.is_some_and(crate::save_history::path_may_be_case_insensitive);
    let mut keys = Vec::new();
    for k in v.0.keys() {
        let same = k == rel
            || store.path(k).is_some_and(|kp| {
                same_file_identity(&kp, target)
                    || (ci
                        && parent.is_some_and(|td| kp.parent().is_some_and(|kd| crate::save_history::same_dir_identity(kd, td)))
                        && name_case_eq(&kp, target))
            });
        if same {
            keys.push(k.clone());
        }
    }
    keys
}

fn bookkeep_restore_paths(
    store: &Store,
    v: &mut Versions,
    writer: &str,
    paths: &[&Path],
    force_advance: bool,
) -> Result<(), String> {
    for p in paths {
        let Some(rel) = store.layout.rel_of(p) else { continue };
        if store.owned_by_another(&rel) {
            continue;
        }
        let bytes = match store.probe_save(&rel) {
            SaveProbe::Present { bytes, .. } => bytes,
            SaveProbe::Missing if !force_advance => continue,
            SaveProbe::Missing => return Err(format!("pocket-sync could not find restored save {rel}")),
            SaveProbe::Unreadable(e) => return Err(format!("pocket-sync could not read restored save {rel}: {e}")),
        };
        let sha = sha256_hex(&bytes);
        let open_copy = !store.copies(&rel).is_empty();
        let matching = matching_version_keys(store, v, p, &rel);
        let mut merged_prev: Option<super::Rec> = None;
        for k in &matching {
            if let Some(rec) = v.0.remove(k) {
                merged_prev = Some(match merged_prev {
                    None => rec,
                    Some(mut acc) => {
                        acc.vv = super::merge(&acc.vv, &rec.vv);
                        acc.marks.extend(rec.marks);
                        acc.orphan |= rec.orphan;
                        if let Some(a) = rec.asking {
                            acc.asking = Some(acc.asking.map_or(a.clone(), |cur| super::merge(&cur, &a)));
                        }
                        if k == &rel {
                            acc.sha = rec.sha;
                        }
                        acc
                    }
                });
            }
        }
        let next = if force_advance {
            super::bookkeep_restore(writer, merged_prev.as_ref(), &sha, open_copy)
        } else {
            super::bookkeep(writer, merged_prev.as_ref(), &sha, open_copy)
        };
        v.0.insert(rel, next);
    }
    Ok(())
}

fn unique(p: PathBuf) -> PathBuf {
    if std::fs::symlink_metadata(&p).is_err() {
        return p;
    }
    let stem = p.file_stem().unwrap_or_default().to_string_lossy().to_string();
    let ext = p.extension().map(|e| format!(".{}", e.to_string_lossy())).unwrap_or_default();
    (2..).map(|n| p.with_file_name(format!("{stem} ({n}){ext}"))).find(|q| std::fs::symlink_metadata(q).is_err()).unwrap_or(p)
}

fn set_mtime(p: &Path, unix: u64) {
    if unix == 0 {
        return;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        if let Ok(f) = std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NOFOLLOW | libc::O_CLOEXEC).open(p) {
            let t = UNIX_EPOCH + Duration::from_secs(unix);
            let _ = f.set_times(std::fs::FileTimes::new().set_modified(t).set_accessed(t));
        }
    }
    #[cfg(not(unix))]
    if let Ok(f) = std::fs::OpenOptions::new().write(true).open(p) {
        let t = UNIX_EPOCH + Duration::from_secs(unix);
        let _ = f.set_times(std::fs::FileTimes::new().set_modified(t).set_accessed(t));
    }
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

// ---------------------------------------------------------------------------------------------------------------
// Randomness & network policy.

fn random<const N: usize>() -> io::Result<[u8; N]> {
    let mut b = [0u8; N];
    std::fs::File::open("/dev/urandom")?.read_exact(&mut b)?;
    Ok(b)
}

/// Connections only from home networks: private, link-local, loopback, and Tailscale's shared address range.
pub fn peer_allowed(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(a) => {
            let o = a.octets();
            a.is_private() || a.is_loopback() || a.is_link_local() || (o[0] == 100 && (o[1] & 0xc0) == 64)
        }
        IpAddr::V6(a) => {
            let s = a.segments();
            a.is_loopback() || (s[0] & 0xffc0) == 0xfe80 || (s[0] & 0xfe00) == 0xfc00
        }
    }
}

fn write_msg(s: &mut TcpStream, first: &str, headers: &[(&str, String)], body: &[u8]) -> io::Result<()> {
    let mut h = format!("{first}\r\nContent-Length: {}\r\nConnection: close\r\n", body.len());
    for (k, v) in headers {
        h.push_str(&format!("{k}: {v}\r\n"));
    }
    h.push_str("\r\n");
    s.write_all(h.as_bytes())?;
    s.write_all(body)
}

fn pct_encode(s: &str) -> String {
    s.bytes()
        .map(|b| if b.is_ascii_alphanumeric() || b"-_.~/".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") })
        .collect()
}

fn pct_decode(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            out.push(u8::from_str_radix(s.get(i + 1..i + 3)?, 16).ok()?);
            i += 3;
        } else {
            out.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn query(target: &str, name: &str) -> Option<String> {
    let q = target.split_once('?')?.1;
    q.split('&').find_map(|kv| kv.split_once('=').filter(|(k, _)| *k == name).and_then(|(_, v)| pct_decode(v)))
}

// ---------------------------------------------------------------------------------------------------------------
// The service: another Pocket asks, this one answers.

/// What the service needs: the saves, the paired Pockets, the code on screen, whether a game runs.
pub struct Service {
    pub store: Arc<Store>,
    pub peers: Mutex<Peers>,
    /// The code shown on this Pocket (Settings → Sync → Pair a Pocket), if any.
    pub pairing: Mutex<Option<Pairing>>,
    /// A game runs here: nothing is written, the index says so.
    pub busy: Box<dyn Fn() -> bool + Send + Sync>,
    /// The port this Pocket's service listens on.
    pub port: u16,
    /// Set by a pairing that just succeeded (the page shows "Paired with …").
    pub paired: Mutex<Option<String>>,
    /// Active CPace v2 pairing handshakes keyed by handshake id.
    handshakes: Mutex<HashMap<String, PendingPair>>,
    /// One-time challenges issued to authenticated peers for mutating requests.
    challenges: Mutex<HashMap<String, (String, Instant)>>,
    /// Replay-detection window of `(peer_id, client_nonce)` pairs for mutating requests.
    seen_nonces: Mutex<VecDeque<((String, String), Instant)>>,
}

impl Service {
    pub fn new(store: Arc<Store>, busy: Box<dyn Fn() -> bool + Send + Sync>, port: u16) -> Service {
        let peers = Peers::load(&store.dir);
        Service {
            store,
            peers: Mutex::new(peers),
            pairing: Mutex::new(None),
            busy,
            port,
            paired: Mutex::new(None),
            handshakes: Mutex::new(HashMap::new()),
            challenges: Mutex::new(HashMap::new()),
            seen_nonces: Mutex::new(VecDeque::new()),
        }
    }

    fn peers(&self) -> std::sync::MutexGuard<'_, Peers> {
        self.peers.lock().unwrap_or_else(|e| e.into_inner())
    }

    /// "Forget this Pocket": its key is gone from memory and from the card, so its requests are refused from now on.
    pub fn forget(&self, id: &str) -> io::Result<()> {
        let mut peers = self.peers();
        peers.forget(id);
        self.store.note(|l| l.forget(id));
        peers.save(&self.store.dir)
    }

    fn issue_challenge(&self, peer_id: &str) -> String {
        let token = random::<16>().map(|b| hex(&b)).unwrap_or_default();
        if token.is_empty() {
            return token;
        }
        let now_t = Instant::now();
        let mut map = self.challenges.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, (_, exp)| *exp > now_t);
        if map.len() >= MAX_CHALLENGES {
            if let Some(oldest) = map.iter().min_by_key(|(_, (_, exp))| *exp).map(|(k, _)| k.clone()) {
                map.remove(&oldest);
            }
        }
        map.insert(token.clone(), (peer_id.to_string(), now_t + CHALLENGE_TTL));
        token
    }

    fn consume_challenge(&self, peer_id: &str, token: &str) -> bool {
        if token.len() != 32 || !token.bytes().all(|b| b.is_ascii_hexdigit()) {
            return false;
        }
        let now_t = Instant::now();
        let mut map = self.challenges.lock().unwrap_or_else(|e| e.into_inner());
        map.retain(|_, (_, exp)| *exp > now_t);
        match map.remove(token) {
            Some((owner, exp)) => owner == peer_id && exp > now_t,
            None => false,
        }
    }

    fn record_mutating_nonce(&self, peer_id: &str, cnonce: &str) -> bool {
        let now_t = Instant::now();
        let mut q = self.seen_nonces.lock().unwrap_or_else(|e| e.into_inner());
        while q.front().is_some_and(|(_, exp)| *exp <= now_t) {
            q.pop_front();
        }
        let key = (peer_id.to_string(), cnonce.to_string());
        if q.iter().any(|(k, _)| *k == key) {
            return false;
        }
        if q.len() >= MAX_SEEN_NONCES {
            q.pop_front();
        }
        q.push_back((key, now_t + NONCE_TTL));
        true
    }
}

/// Accepts connections until `stop` is set (checked at least every 200 ms).
pub fn serve(listener: TcpListener, svc: Arc<Service>, stop: Arc<AtomicBool>) {
    let _ = listener.set_nonblocking(true);
    while !stop.load(Ordering::Relaxed) {
        match listener.accept() {
            Ok((s, from)) => {
                if !peer_allowed(from.ip()) {
                    continue;
                }
                let _ = s.set_nonblocking(false);
                let _ = s.set_read_timeout(Some(IO_TIMEOUT));
                let _ = s.set_write_timeout(Some(IO_TIMEOUT));
                handle_conn(s, from, &svc);
            }
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => std::thread::sleep(Duration::from_millis(200)),
            Err(_) => std::thread::sleep(Duration::from_millis(200)),
        }
    }
}

fn route_body_limit(method: &str, path: &str) -> Option<usize> {
    match (method, path) {
        ("POST", "/pair/v2/init") | ("POST", "/pair/v2/finish") => Some(MAX_PAIR_BODY),
        ("GET", "/index") | ("GET", "/game") | ("GET", "/file") | ("GET", "/challenge") => Some(MAX_GET_BODY),
        ("POST", "/same") | ("POST", "/mark") | ("POST", "/get-many") => Some(MAX_CTRL_BODY + AEAD_TAG_LEN),
        ("PUT", "/file") | ("POST", "/offer") => Some(super::MAX_SAVE as usize + AEAD_TAG_LEN + 64),
        ("POST", "/put-many") => Some(MAX_BUNDLE_BODY),
        _ => None,
    }
}

fn handle_conn(mut s: TcpStream, from: SocketAddr, svc: &Service) {
    let deadline = Instant::now() + CONN_DEADLINE;
    let head = match read_http_head_bounded(&mut s, deadline, IO_TIMEOUT, || false) {
        Ok(h) => h,
        Err(HttpReadError::HeaderTooLarge) => {
            let _ = write_msg(&mut s, "HTTP/1.1 431 TooLarge", &[], b"");
            return;
        }
        Err(_) => {
            let _ = write_msg(&mut s, "HTTP/1.1 400 Bad", &[], b"");
            return;
        }
    };
    let mut parts = head.first.split(' ');
    let (method, target) = (parts.next().unwrap_or("").to_string(), parts.next().unwrap_or("").to_string());
    let path = target.split('?').next().unwrap_or("").to_string();
    let proto_hdr = [("X-Pocket-Proto", PROTO_V2.to_string())];

    // Legacy plaintext `/pair` is permanently disabled.
    if method == "POST" && path == "/pair" {
        let _ = write_msg(&mut s, "HTTP/1.1 426 Upgrade", &proto_hdr, b"{\"error\":\"upgrade required\"}");
        return;
    }

    // Password-authenticated CPace-X25519 pairing (v2), strictly bounded before reading body.
    if method == "POST" && (path == "/pair/v2/init" || path == "/pair/v2/finish") {
        let Ok(body) = read_http_body_bounded(&mut s, head.leftover, head.content_length, MAX_PAIR_BODY, deadline, IO_TIMEOUT, || false) else {
            let _ = write_msg(&mut s, "HTTP/1.1 400 Bad", &proto_hdr, b"");
            return;
        };
        let (status, resp) = if path == "/pair/v2/init" {
            handle_pair_init(svc, &body, from)
        } else {
            handle_pair_finish(svc, &body, from)
        };
        let _ = write_msg(&mut s, &format!("HTTP/1.1 {status} X"), &proto_hdr, resp.to_string().as_bytes());
        return;
    }

    // All non-pairing routes require v2 authentication verified BEFORE allocating any body buffer!
    let Some(max_body) = route_body_limit(&method, &path) else {
        let _ = write_msg(&mut s, "HTTP/1.1 404 NotFound", &proto_hdr, b"");
        return;
    };
    if head.headers.get("x-pocket-proto").map(String::as_str) != Some(PROTO_V2) {
        let _ = write_msg(&mut s, "HTTP/1.1 426 Upgrade", &proto_hdr, b"");
        return;
    }
    let to_id = head.headers.get("x-pocket-to").map(String::as_str).unwrap_or("");
    if to_id != svc.store.me.id {
        let _ = write_msg(&mut s, "HTTP/1.1 401 Unpaired", &proto_hdr, b"");
        return;
    }
    let Some(cnonce) = head.headers.get("x-pocket-nonce").filter(|n| n.len() == 32 && n.bytes().all(|b| b.is_ascii_hexdigit())).cloned() else {
        let _ = write_msg(&mut s, "HTTP/1.1 400 Bad", &proto_hdr, b"");
        return;
    };
    let challenge = head.headers.get("x-pocket-challenge").cloned().unwrap_or_default();
    let head_sig = head.headers.get("x-pocket-head-sig").cloned().unwrap_or_default();

    let peer = head.headers.get("x-pocket-id").and_then(|id| {
        let mut peers = svc.peers();
        if peers.get(id).is_none() {
            *peers = Peers::load(&svc.store.dir);
        }
        peers.get(id).cloned()
    });
    // Legacy v1 plaintext-paired keys (`!p.is_v2()`) are rejected until re-paired via CPace v2.
    let Some(peer) = peer.filter(|p| {
        if !p.is_v2() {
            return false;
        }
        let expected = sign_req_head_v2(
            &p.key,
            &p.id,
            &svc.store.me.id,
            &method,
            &target,
            &cnonce,
            &challenge,
            head.content_length,
        );
        eq_ct(head_sig.as_bytes(), expected.as_bytes())
    }) else {
        let _ = write_msg(&mut s, "HTTP/1.1 401 Unpaired", &proto_hdr, b"");
        return;
    };

    // Header authentication passed BEFORE any body allocation! Now enforce per-route body limit.
    if head.content_length < AEAD_TAG_LEN || head.content_length > max_body {
        let _ = write_msg(&mut s, "HTTP/1.1 413 TooLarge", &proto_hdr, b"");
        return;
    }

    // Mutating requests MUST present a fresh, unspent server challenge and unique client nonce.
    let mutating = method != "GET";
    if mutating && (!svc.consume_challenge(&peer.id, &challenge) || !svc.record_mutating_nonce(&peer.id, &cnonce)) {
        let snonce = random::<16>().map(|b| hex(&b)).unwrap_or_default();
        let next_challenge = svc.issue_challenge(&peer.id);
        let (ct, rsig) = seal_resp_v2(
            &peer.key,
            &svc.store.me.id,
            &peer.id,
            409,
            &method,
            &target,
            &cnonce,
            &snonce,
            &head_sig,
            &next_challenge,
            b"stale challenge",
        );
        let _ = write_msg(
            &mut s,
            "HTTP/1.1 409 Replay",
            &[
                ("X-Pocket-Proto", PROTO_V2.to_string()),
                ("X-Pocket-SNonce", snonce),
                ("X-Pocket-Challenge", next_challenge),
                ("X-Pocket-Head-Sig", rsig),
            ],
            &ct,
        );
        return;
    }

    let ct_body = match read_http_body_bounded(&mut s, head.leftover, head.content_length, max_body, deadline, IO_TIMEOUT, || false) {
        Ok(b) => b,
        Err(HttpReadError::BodyTooLarge) => {
            let _ = write_msg(&mut s, "HTTP/1.1 413 TooLarge", &proto_hdr, b"");
            return;
        }
        Err(_) => {
            let _ = write_msg(&mut s, "HTTP/1.1 400 Bad", &proto_hdr, b"");
            return;
        }
    };

    let Some(plain_body) = open_req_v2(&peer.key, &peer.id, &svc.store.me.id, &method, &target, &cnonce, &challenge, &ct_body) else {
        let _ = write_msg(&mut s, "HTTP/1.1 401 Unpaired", &proto_hdr, b"");
        return;
    };

    let (status, extra, resp_plain) = handle(svc, &peer, &method, &path, &target, &plain_body);
    let snonce = random::<16>().map(|b| hex(&b)).unwrap_or_default();
    let issued_challenge = if matches!(path.as_str(), "/index" | "/game" | "/challenge") || status == 200 {
        svc.issue_challenge(&peer.id)
    } else {
        String::new()
    };
    let (resp_ct, rhead_sig) = seal_resp_v2(
        &peer.key,
        &svc.store.me.id,
        &peer.id,
        status,
        &method,
        &target,
        &cnonce,
        &snonce,
        &head_sig,
        &issued_challenge,
        &resp_plain,
    );
    let mut headers = vec![
        ("X-Pocket-Proto", PROTO_V2.to_string()),
        ("X-Pocket-SNonce", snonce),
        ("X-Pocket-Head-Sig", rhead_sig),
    ];
    if !issued_challenge.is_empty() {
        headers.push(("X-Pocket-Challenge", issued_challenge));
    }
    headers.extend(extra);
    let _ = write_msg(&mut s, &format!("HTTP/1.1 {status} X"), &headers, &resp_ct);
}

fn handle_pair_init(svc: &Service, body: &[u8], from: SocketAddr) -> (u16, Value) {
    let pairing = svc.pairing.lock().unwrap_or_else(|e| e.into_inner());
    let Some(p) = pairing.as_ref().filter(|p| !p.expired(Instant::now())) else {
        return (403, json!({"error": "no code"}));
    };
    let code = p.code.clone();
    drop(pairing);

    let v: Value = serde_json::from_slice(body).unwrap_or_default();
    if v["v"].as_u64() != Some(2) {
        return (400, json!({"error": "version"}));
    }
    let client_id = v["id"].as_str().unwrap_or("").to_string();
    if !super::valid_id(&client_id) || client_id == svc.store.me.id {
        return (400, json!({"error": "id"}));
    }
    if let Some(exp_id) = v["expected_id"].as_str() {
        if exp_id != svc.store.me.id {
            return (403, json!({"error": "wrong peer"}));
        }
    }
    let Some(cnonce) = v["cnonce"].as_str().and_then(unhex).and_then(|b| <[u8; 16]>::try_from(b).ok()) else {
        return (400, json!({"error": "nonce"}));
    };
    let port = v["port"].as_u64().and_then(|p| u16::try_from(p).ok()).unwrap_or(PORT);
    let client_name = clean_name(v["name"].as_str().unwrap_or(""));

    let (Ok(snonce), Ok(yb_scalar), Ok(hs_raw)) = (random::<16>(), random::<32>(), random::<16>()) else {
        return (500, json!({"error": "random"}));
    };
    let Some(gen) = cpace_generator(&code, &client_id, &svc.store.me.id, &cnonce, &snonce) else {
        return (500, json!({"error": "crypto"}));
    };
    let Some(yb_pub) = x25519(&yb_scalar, &gen) else {
        return (500, json!({"error": "crypto"}));
    };
    let hs_id = hex(&hs_raw);
    let now_t = Instant::now();
    let mut hs_map = svc.handshakes.lock().unwrap_or_else(|e| e.into_inner());
    hs_map.retain(|_, st| now_t.saturating_duration_since(st.created) < HANDSHAKE_TTL);
    if hs_map.len() >= MAX_HANDSHAKES {
        if let Some(oldest) = hs_map.iter().min_by_key(|(_, st)| st.created).map(|(k, _)| k.clone()) {
            hs_map.remove(&oldest);
        }
    }
    hs_map.insert(
        hs_id.clone(),
        PendingPair {
            client_id,
            client_name,
            client_addr: SocketAddr::new(from.ip(), port),
            code_sha: sha256_hex(code.as_bytes()),
            cnonce,
            snonce,
            yb_scalar,
            yb_pub,
            created: now_t,
        },
    );
    (
        200,
        json!({
            "v": 2,
            "hs": hs_id,
            "id": svc.store.me.id,
            "name": svc.store.me.name,
            "snonce": hex(&snonce),
            "yb": hex(&yb_pub),
        }),
    )
}

fn handle_pair_finish(svc: &Service, body: &[u8], from: SocketAddr) -> (u16, Value) {
    let v: Value = serde_json::from_slice(body).unwrap_or_default();
    if v["v"].as_u64() != Some(2) {
        return (400, json!({"error": "version"}));
    }
    let Some(hs_id) = v["hs"].as_str() else {
        return (400, json!({"error": "hs"}));
    };
    let Some(ya) = v["ya"].as_str().and_then(unhex).and_then(|b| <[u8; 32]>::try_from(b).ok()) else {
        return (400, json!({"error": "ya"}));
    };
    let Some(client_confirm) = v["confirm"].as_str().and_then(unhex).and_then(|b| <[u8; 32]>::try_from(b).ok()) else {
        return (400, json!({"error": "confirm"}));
    };

    let pending = {
        let mut hs_map = svc.handshakes.lock().unwrap_or_else(|e| e.into_inner());
        let now_t = Instant::now();
        hs_map.retain(|_, st| now_t.saturating_duration_since(st.created) < HANDSHAKE_TTL);
        hs_map.remove(hs_id)
    };
    let Some(st) = pending else {
        return (403, json!({"error": "no code"}));
    };
    if st.client_addr.ip() != from.ip() {
        return (403, json!({"error": "wrong peer"}));
    }

    let mut pairing = svc.pairing.lock().unwrap_or_else(|e| e.into_inner());
    let Some(p) = pairing.as_mut().filter(|p| !p.expired(Instant::now())) else {
        return (403, json!({"error": "no code"}));
    };
    if !eq_ct(sha256_hex(p.code.as_bytes()).as_bytes(), st.code_sha.as_bytes()) {
        return (403, json!({"error": "no code"}));
    }
    let Some(shared_k) = x25519(&st.yb_scalar, &ya) else {
        p.tries_left = p.tries_left.saturating_sub(1);
        drop(pairing);
        std::thread::sleep(Duration::from_secs(1));
        return (403, json!({"error": "wrong code"}));
    };
    let (expected_client_confirm, server_confirm, peer_key) = cpace_derive(
        &st.client_id,
        &svc.store.me.id,
        &st.cnonce,
        &st.snonce,
        &ya,
        &st.yb_pub,
        &shared_k,
    );
    if !eq_ct(&client_confirm, &expected_client_confirm) {
        p.tries_left = p.tries_left.saturating_sub(1);
        drop(pairing);
        std::thread::sleep(Duration::from_secs(1));
        return (403, json!({"error": "wrong code"}));
    }

    let peer = Peer {
        id: st.client_id,
        name: st.client_name.clone(),
        addr: st.client_addr.to_string(),
        key: peer_key,
        proto: PROTO_VERSION,
    };
    let mut peers = svc.peers();
    peers.put(peer);
    if peers.save(&svc.store.dir).is_err() {
        return (500, json!({"error": "save"}));
    }
    *pairing = None;
    svc.handshakes.lock().unwrap_or_else(|e| e.into_inner()).clear();
    *svc.paired.lock().unwrap_or_else(|e| e.into_inner()) = Some(st.client_name);
    (200, json!({"v": 2, "confirm": hex(&server_confirm)}))
}

type Answer = (u16, Vec<(&'static str, String)>, Vec<u8>);

fn handle(svc: &Service, peer: &Peer, method: &str, path: &str, target: &str, body: &[u8]) -> Answer {
    let store = &svc.store;
    let list = store.owned_list();
    let restore_blocked = store.sync_blocked();
    let busy = (svc.busy)() || restore_blocked;
    // Closed, or closed while the answer was read (`Store::open_since`): the other Pocket hears "busy" and nothing else.
    let closed = || (423, vec![], b"saves can't go now".to_vec());
    let write = method != "GET";
    if write && busy {
        return (423, vec![], b"a game is running".to_vec());
    }
    match (method, path) {
        ("GET", "/challenge") => (200, vec![], b"ok".to_vec()),
        ("GET", "/index") => {
            let not_now = || {
                let v = json!({"id": store.me.id, "name": store.me.name, "busy": true, "saves": []});
                (200, vec![], v.to_string().into_bytes())
            };
            if busy {
                return not_now();
            }
            let index = store.index_checked();
            // Closed while it was read: what it holds is no answer.
            if !store.open_since(list) {
                return not_now();
            }
            match index {
                Some(idx) => {
                    let v = json!({"id": store.me.id, "name": store.me.name, "busy": false,
                                   "saves": idx.iter().map(Entry::to_json).collect::<Vec<_>>()});
                    (200, vec![], v.to_string().into_bytes())
                }
                None => (409, vec![], b"record unavailable".to_vec()),
            }
        }
        // Targeted single-game status query (used by low-RAM clients like Miyoo Mini).
        ("GET", "/game") => {
            let Some(system) = query(target, "system").filter(|s| !s.is_empty()) else {
                return (400, vec![], vec![]);
            };
            let Some(stem) = query(target, "stem").filter(|s| !s.is_empty()) else {
                return (400, vec![], vec![]);
            };
            let req_rel = query(target, "rel");
            let req_crc = query(target, "crc").filter(|c| !c.is_empty()).and_then(|c| u32::from_str_radix(&c, 16).ok());
            let ext = query(target, "ext").unwrap_or_else(|| "srm".to_string());
            let not_now = || {
                let v = json!({
                    "id": store.me.id,
                    "name": store.me.name,
                    "busy": true,
                    "has_rom": false,
                    "ambiguous": false,
                    "has_rtc": false,
                    "unreadable": false,
                    "owned_elsewhere": false,
                    "writable": false,
                    "target_rel": null,
                    "format": ext,
                    "save": null,
                });
                (200, vec![], v.to_string().into_bytes())
            };
            if busy {
                return not_now();
            }
            #[cfg(test)]
            store.at_ask_step(path);
            let crc_path = store.dir.join("crc-cache.json");
            let mut crcs = CrcCache::load(&crc_path);
            let before_crcs = crcs.clone();
            let inspected = store.versions(|v| {
                inspect_single_game(&store.me.id, &store.layout, v, &mut crcs, &system, req_rel.as_deref(), &stem, req_crc, &ext)
            });
            if crcs != before_crcs {
                let _ = crcs.save(&crc_path);
            }
            // Closed while it was looked at: that comes first, whatever the look found.
            if !store.open_since(list) {
                return not_now();
            }
            let Some(gs) = inspected else {
                return (409, vec![], b"record unavailable".to_vec());
            };
            let owned = gs.target_rel.as_deref().is_some_and(|r| store.owned_by_another(r))
                || req_rel.as_deref().is_some_and(|r| store.owned_by_another(r));
            let writable = gs.has_rom && !gs.ambiguous && !gs.has_rtc && !gs.unreadable && !owned;
            let save_json = if owned { None } else { gs.entry.as_ref().map(Entry::to_json) };
            let v = json!({
                "id": store.me.id,
                "name": store.me.name,
                "busy": false,
                "has_rom": gs.has_rom,
                "ambiguous": gs.ambiguous,
                "has_rtc": gs.has_rtc,
                "unreadable": gs.unreadable,
                "owned_elsewhere": owned,
                "writable": writable,
                "target_rel": gs.target_rel,
                "format": ext,
                "save": save_json,
            });
            if !store.open_since(list) {
                return not_now();
            }
            (200, vec![], v.to_string().into_bytes())
        }
        ("GET", "/file") => {
            if restore_blocked {
                return closed();
            }
            let Some(rel) = query(target, "rel") else { return (400, vec![], vec![]) };
            #[cfg(test)]
            store.at_ask_step(path);
            let refused = safe_rel(&rel).is_none() || store.owned_by_another(&rel);
            // A game that became another owner's under this very request: the list changed, and that is "busy".
            if !store.open_since(list) {
                return closed();
            }
            if refused {
                return (400, vec![], vec![]);
            }
            match store.probe_for_peer(&rel, list) {
                Some(SaveProbe::Present { bytes, mtime, .. }) => (200, vec![("X-Pocket-Mtime", mtime.to_string())], bytes),
                Some(SaveProbe::Missing) => (404, vec![], vec![]),
                Some(SaveProbe::Unreadable(_)) => (500, vec![], b"unreadable".to_vec()),
                None => closed(),
            }
        }
        ("PUT", "/file") => {
            let (Some(rel), Some(e)) = (query(target, "rel"), entry_of(target, body)) else { return (400, vec![], vec![]) };
            let expect = query(target, "expect").unwrap_or_default();
            let no_rtc = query(target, "no_rtc").as_deref() == Some("1");
            let require_rom = query(target, "require_rom").as_deref() == Some("1");
            let mut crcs = store.crcs();
            let res = store.versions(|v| put_one(store, v, &mut crcs, &e, &rel, &expect, body, no_rtc, require_rom));
            store.keep_crcs(&crcs);
            match res {
                Some(Ok((rel, closed))) => {
                    if closed {
                        store.clear_copies(&rel);
                    }
                    store.note_received(&peer.id, vec![rel.clone()]);
                    (200, vec![], rel.into_bytes())
                }
                Some(Err((code, msg))) => (code, vec![], msg.into_bytes()),
                None => (409, vec![], b"newer record".to_vec()),
            }
        }
        ("POST", "/put-many") => {
            let Some((head, parts)) = unbundle(body) else { return (400, vec![], vec![]) };
            let files = head["files"].as_array().cloned().unwrap_or_default();
            // One CRC cache for the whole bundle: each game file is read once, not once per save placed beside it.
            let mut crcs = store.crcs();
            let res = store.versions(|v| {
                files
                    .iter()
                    .zip(&parts)
                    .map(|(f, bytes)| {
                        let (Some(rel), Some(t)) = (f["rel"].as_str(), f["target"].as_str()) else { return Err((400, "bad".to_string())) };
                        let Some(e) = entry_of(t, bytes) else { return Err((400, "bad".to_string())) };
                        put_one(store, v, &mut crcs, &e, rel, f["expect"].as_str().unwrap_or("none"), bytes, false, false)
                    })
                    .collect::<Vec<_>>()
            });
            store.keep_crcs(&crcs);
            let Some(results) = res else { return (409, vec![], b"newer record".to_vec()) };
            let out: Vec<Value> = results
                .iter()
                .map(|r| match r {
                    Ok((rel, closed)) => {
                        if *closed {
                            store.clear_copies(rel);
                        }
                        json!({"status": 200, "rel": rel})
                    }
                    Err((code, _)) => json!({"status": code}),
                })
                .collect();
            store.note_received(&peer.id, results.iter().filter_map(|r| r.as_ref().ok().map(|(rel, _)| rel.clone())).collect());
            (200, vec![], json!({"results": out}).to_string().into_bytes())
        }
        ("POST", "/get-many") => {
            let v: Value = serde_json::from_slice(body).unwrap_or_default();
            let rels: Vec<String> = v["rels"]
                .as_array()
                .map(|a| a.iter().filter_map(|r| r.as_str().map(str::to_string)).collect())
                .unwrap_or_default();
            let mut head = Vec::new();
            let mut parts: Vec<Vec<u8>> = Vec::new();
            let mut total_bytes: usize = 0;
            for rel in rels.iter().take(MAX_BATCH) {
                let Some(probe) = store.probe_for_peer(rel, list) else { return closed() };
                match probe {
                    SaveProbe::Present { bytes, mtime, .. } => {
                        if total_bytes > 0 && total_bytes.saturating_add(bytes.len()) > MAX_BUNDLE_PAYLOAD {
                            return (413, vec![], vec![]);
                        }
                        total_bytes = total_bytes.saturating_add(bytes.len());
                        head.push(json!({"rel": rel, "size": bytes.len(), "mtime": mtime, "found": true}));
                        parts.push(bytes);
                    }
                    _ => {
                        head.push(json!({"rel": rel, "size": 0, "mtime": 0, "found": false}));
                        parts.push(Vec::new());
                    }
                }
            }
            let refs: Vec<&[u8]> = parts.iter().map(Vec::as_slice).collect();
            let answer = bundle(&json!({"files": head}), &refs);
            // The whole bundle goes by one list, or none of it goes.
            if !store.open_since(list) {
                return closed();
            }
            (200, vec![], answer)
        }
        ("POST", "/offer") => {
            let (Some(rel), Some(e)) = (query(target, "rel"), entry_of(target, body)) else { return (400, vec![], vec![]) };
            let no_rtc = query(target, "no_rtc").as_deref() == Some("1");
            let res = store.versions(|v| {
                if store.sync_blocked() || (no_rtc && has_rtc_sidecar(&store.layout, &rel)) {
                    return None;
                }
                let _game = store.hold_game(&rel)?;
                let r = v.0.get_mut(&rel).filter(|r| r.asking.is_some())?;
                store.add_copy(&rel, body, e.mtime, &peer.id).ok()?;
                Some(offered(r, &e))
            });
            match res.flatten() {
                Some(whole) => (200, vec![], vv_str(&whole).into_bytes()),
                None => (409, vec![], vec![]),
            }
        }
        ("POST", "/mark") => {
            let v: Value = serde_json::from_slice(body).unwrap_or_default();
            let (Some(rel), Some(sha), Some(q)) = (v["rel"].as_str(), v["sha"].as_str(), v["q"].as_str().and_then(vv_parse)) else {
                return (400, vec![], vec![]);
            };
            let ok = store.versions(|vs| !store.sync_blocked() && vs.0.get_mut(rel).is_some_and(|r| mark(r, sha, &q)));
            (if ok == Some(true) { 200 } else { 409 }, vec![], vec![])
        }
        ("POST", "/same") => {
            let v: Value = serde_json::from_slice(body).unwrap_or_default();
            let (Some(rel), Some(e)) = (v["rel"].as_str().map(str::to_string), Entry::from_json(&v["entry"])) else {
                return (400, vec![], vec![]);
            };
            let no_rtc = v["no_rtc"].as_bool().unwrap_or(false);
            let res = store.versions(|vs| {
                if store.sync_blocked() || (no_rtc && has_rtc_sidecar(&store.layout, &rel)) {
                    return None;
                }
                if !matches!(store.probe_save(&rel), SaveProbe::Present { sha, .. } if sha == e.sha) {
                    return None;
                }
                let r = vs.0.get_mut(&rel).filter(|r| r.sha == e.sha)?;
                let before = r.clone();
                same(r, &e);
                Some(answered(Some(&before), r))
            });
            match res.flatten() {
                Some(closed) => {
                    if closed {
                        store.clear_copies(&rel);
                    }
                    (200, vec![], vec![])
                }
                None => (409, vec![], vec![]),
            }
        }
        _ => (404, vec![], vec![]),
    }
}

/// One save under the record lock: distinguishes Missing / Present / Unreadable, enforces RTC
/// sidecar lock at the final resolved destination, checks game CRC before commit, uses
/// `RENAME_NOREPLACE` for `expect=none`, and requires a verified durable backup before any
/// replacement.
#[allow(clippy::too_many_arguments)]
fn put_one(
    store: &Store,
    v: &mut Versions,
    crcs: &mut CrcCache,
    e: &Entry,
    rel: &str,
    expect: &str,
    bytes: &[u8],
    no_rtc: bool,
    require_rom: bool,
) -> Result<(String, bool), (u16, String)> {
    if store.sync_blocked() {
        return Err((423, "busy".into()));
    }
    let mut rel = rel.to_string();
    if expect == "none" {
        let t = e.crc.and_then(|c| super::target(&store.layout, crcs, &e.system, &e.ext, c));
        if let Some(t) = t {
            rel = t;
        }
    }
    if safe_rel(&rel).is_none() {
        return Err((400, "bad path".into()));
    }
    if store.path(&rel).is_none() {
        return Err((404, "no game".into()));
    }
    if require_rom && expect == "none" && !rom_exists_for_rel(&store.layout, &rel) {
        return Err((404, "no game".into()));
    }
    // Check RTC sidecar at the FINAL resolved destination under the write lock (even on first SRAM!).
    if no_rtc && has_rtc_sidecar(&store.layout, &rel) {
        return Err((409, "clock sidecar present".into()));
    }
    if !crcs.matches_game(&store.layout, &rel, e.crc) {
        return Err((409, "game mismatch".into()));
    }

    let Some(_game) = store.hold_game(&rel) else { return Err((423, "busy".into())) };
    let probe = store.probe_save(&rel);
    match probe {
        SaveProbe::Unreadable(_) => {
            // NEVER overwrite an existing unreadable save!
            return Err((409, "save unreadable".into()));
        }
        SaveProbe::Missing => {
            if expect != "none" {
                return Err((409, "expected existing save".into()));
            }
            if super::collides(&store.layout, &rel) {
                return Err((409, "case collision".into()));
            }
            match store.write_new_no_replace(&rel, bytes, e.mtime) {
                Ok(true) => {}
                Ok(false) => return Err((409, "appeared concurrently".into())),
                Err(_) => return Err((500, "write failed".into())),
            }
        }
        SaveProbe::Present { sha, bytes: old_bytes, .. } => {
            if expect == "none" || sha != expect {
                return Err((409, "version mismatch".into()));
            }
            let before = v.0.get(&rel).cloned();
            if before.as_ref().is_some_and(|b| !super::le(&b.vv, &e.vv)) {
                return Err((409, "vector advanced".into()));
            }
            store
                .replace_with_verified_backup(&rel, &old_bytes, bytes, e.mtime)
                .map_err(|_| (500u16, "backup or write failed".to_string()))?;
        }
    }

    let before = v.0.get(&rel).cloned();
    let r = received(before.as_ref(), e);
    let closed = answered(before.as_ref(), &r);
    v.0.insert(rel.clone(), r);
    Ok((rel, closed))
}

fn bundle(head: &Value, parts: &[&[u8]]) -> Vec<u8> {
    let h = head.to_string();
    let mut out = format!("{}\n{h}", h.len()).into_bytes();
    for p in parts {
        out.extend_from_slice(p);
    }
    out
}

fn unbundle(body: &[u8]) -> Option<(Value, Vec<&[u8]>)> {
    let nl = body.iter().position(|&b| b == b'\n').filter(|&i| i <= 10)?;
    let len: usize = std::str::from_utf8(&body[..nl]).ok()?.parse().ok()?;
    let head: Value = serde_json::from_slice(body.get(nl + 1..nl + 1 + len)?).ok()?;
    let mut at = nl + 1 + len;
    let mut parts = Vec::new();
    for f in head["files"].as_array()?.iter().take(MAX_BATCH) {
        let n = usize::try_from(f["size"].as_u64()?).ok()?;
        parts.push(body.get(at..at.checked_add(n)?)?);
        at += n;
    }
    (at == body.len()).then_some((head, parts))
}

fn entry_of(target: &str, body: &[u8]) -> Option<Entry> {
    let rel = query(target, "rel")?;
    let mut v = json!({"rel": rel, "sha": sha256_hex(body), "size": body.len(), "vv": query(target, "vv")?,
                       "mtime": query(target, "mtime").and_then(|m| m.parse::<u64>().ok()).unwrap_or(0)});
    if let Some(c) = query(target, "crc").and_then(|c| u32::from_str_radix(&c, 16).ok()) {
        v["crc"] = c.into();
    }
    if let Some(m) = query(target, "marks").filter(|m| !m.is_empty()) {
        v["marks"] = m.split(';').map(Value::from).collect();
    }
    Entry::from_json(&v)
}

fn entry_query(e: &Entry) -> String {
    let marks: Vec<String> = e.marks.iter().map(vv_str).collect();
    format!(
        "rel={}&vv={}&mtime={}&crc={}&marks={}",
        pct_encode(&e.rel),
        pct_encode(&vv_str(&e.vv)),
        e.mtime,
        e.crc.map_or(String::new(), |c| format!("{c:08x}")),
        pct_encode(&marks.join(";"))
    )
}

// ---------------------------------------------------------------------------------------------------------------
// The other side: this Pocket asks (v2 PAKE + AEAD + one-time challenges).

/// Why a sync with a Pocket did not happen.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum SyncError {
    Unreachable,
    Busy,
    Unpaired,
    /// The other Pocket runs a different Pocket Sync protocol version: update both devices.
    Incompatible,
    Bad,
}

/// What one sync did, for the line on the shelf.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub sent: Vec<String>,
    pub fetched: Vec<String>,
    pub asked: Vec<String>,
    pub offered: Vec<String>,
    pub waiting: usize,
    pub same: usize,
    pub failed: Vec<String>,
    pub no_place: usize,
}

struct Conn<'a> {
    peer: &'a Peer,
    me: &'a str,
}

impl Conn<'_> {
    fn call(&self, method: &str, target: &str, body: &[u8]) -> Result<(u16, BTreeMap<String, String>, Vec<u8>), SyncError> {
        let challenge = if method != "GET" {
            let (st, h, _) = self.call_raw("GET", "/challenge", b"", "")?;
            if st != 200 {
                return Err(SyncError::Bad);
            }
            h.get("x-pocket-challenge").cloned().unwrap_or_default()
        } else {
            String::new()
        };
        self.call_raw(method, target, body, &challenge)
    }

    fn call_raw(
        &self,
        method: &str,
        target: &str,
        body: &[u8],
        challenge: &str,
    ) -> Result<(u16, BTreeMap<String, String>, Vec<u8>), SyncError> {
        let addr: SocketAddr = self.peer.addr.parse().map_err(|_| SyncError::Unreachable)?;
        let mut s = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT).map_err(|_| SyncError::Unreachable)?;
        let _ = s.set_read_timeout(Some(IO_TIMEOUT));
        let _ = s.set_write_timeout(Some(IO_TIMEOUT));

        let cnonce = hex(&random::<16>().map_err(|_| SyncError::Bad)?);
        let (ct, head_sig) = seal_req_v2(&self.peer.key, self.me, &self.peer.id, method, target, &cnonce, challenge, body);
        let mut req_headers = vec![
            ("X-Pocket-Proto", PROTO_V2.to_string()),
            ("X-Pocket-Id", self.me.to_string()),
            ("X-Pocket-To", self.peer.id.clone()),
            ("X-Pocket-Nonce", cnonce.clone()),
            ("X-Pocket-Head-Sig", head_sig.clone()),
        ];
        if !challenge.is_empty() {
            req_headers.push(("X-Pocket-Challenge", challenge.to_string()));
        }
        write_msg(&mut s, &format!("{method} {target} HTTP/1.1"), &req_headers, &ct)
            .map_err(|_| SyncError::Unreachable)?;

        let deadline = Instant::now() + CONN_DEADLINE;
        let head = read_http_head_bounded(&mut s, deadline, IO_TIMEOUT, || false).map_err(|_| SyncError::Unreachable)?;
        let status: u16 = head.first.split(' ').nth(1).and_then(|v| v.parse().ok()).ok_or(SyncError::Bad)?;
        if status == 426 {
            return Err(SyncError::Incompatible);
        }
        if status == 401 {
            return if head.headers.get("x-pocket-proto").map(String::as_str) == Some(PROTO_V2) {
                Err(SyncError::Unpaired)
            } else {
                Err(SyncError::Incompatible)
            };
        }
        if head.headers.get("x-pocket-proto").map(String::as_str) != Some(PROTO_V2) {
            return Err(if head.headers.contains_key("x-pocket-sig") {
                SyncError::Incompatible
            } else {
                SyncError::Bad
            });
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
            &head_sig,
            &issued_challenge,
            head.content_length,
        );
        if !eq_ct(resp_head_sig.as_bytes(), expected_sig.as_bytes()) {
            return Err(SyncError::Bad);
        }
        let ct_resp = read_http_body_bounded(&mut s, head.leftover, head.content_length, MAX_BUNDLE_BODY, deadline, IO_TIMEOUT, || false)
            .map_err(|_| SyncError::Unreachable)?;
        let plain = open_resp_v2(
            &self.peer.key,
            &self.peer.id,
            self.me,
            status,
            method,
            target,
            &cnonce,
            &snonce,
            &head_sig,
            &issued_challenge,
            &ct_resp,
        )
        .ok_or(SyncError::Bad)?;
        if status == 423 {
            return Err(SyncError::Busy);
        }
        Ok((status, head.headers, plain))
    }
}

fn pair_http_json(addr: SocketAddr, path: &str, body: &Value) -> Result<(u16, Value), SyncError> {
    let mut s = TcpStream::connect_timeout(&addr, CONNECT_TIMEOUT).map_err(|_| SyncError::Unreachable)?;
    let _ = s.set_read_timeout(Some(IO_TIMEOUT));
    let _ = s.set_write_timeout(Some(IO_TIMEOUT));
    write_msg(&mut s, &format!("POST {path} HTTP/1.1"), &[], body.to_string().as_bytes())
        .map_err(|_| SyncError::Unreachable)?;
    let deadline = Instant::now() + CONN_DEADLINE;
    let head = read_http_head_bounded(&mut s, deadline, IO_TIMEOUT, || false).map_err(|_| SyncError::Unreachable)?;
    let status: u16 = head.first.split(' ').nth(1).and_then(|v| v.parse().ok()).ok_or(SyncError::Bad)?;
    let raw = read_http_body_bounded(&mut s, head.leftover, head.content_length, MAX_PAIR_BODY, deadline, IO_TIMEOUT, || false)
        .map_err(|_| SyncError::Unreachable)?;
    let v: Value = serde_json::from_slice(&raw).unwrap_or_default();
    Ok((status, v))
}

/// Pairs with the Pocket at `addr` that shows `code` via CPace-X25519 PAKE v2 with mutual key
/// confirmation; the PIN and permanent key never cross the network in plaintext.
pub fn pair(store: &Store, peers: &mut Peers, addr: SocketAddr, code: &str, my_port: u16) -> Result<Peer, SyncError> {
    pair_expected(store, peers, addr, code, my_port, None)
}

/// [`pair`] additionally binding the expected peer id learned from discovery.
pub fn pair_expected(
    store: &Store,
    peers: &mut Peers,
    addr: SocketAddr,
    code: &str,
    my_port: u16,
    expected_id: Option<&str>,
) -> Result<Peer, SyncError> {
    let cnonce = random::<16>().map_err(|_| SyncError::Bad)?;
    let mut init_req = json!({
        "v": 2,
        "id": store.me.id,
        "name": store.me.name,
        "port": my_port,
        "cnonce": hex(&cnonce),
    });
    if let Some(eid) = expected_id {
        init_req["expected_id"] = Value::from(eid);
    }
    let (st1, v1) = pair_http_json(addr, "/pair/v2/init", &init_req)?;
    if matches!(st1, 401 | 404 | 426) {
        return Err(SyncError::Incompatible);
    }
    if st1 != 200 {
        return Err(if st1 == 403 { SyncError::Unpaired } else { SyncError::Bad });
    }
    if v1["v"].as_u64() != Some(PROTO_VERSION as u64) {
        return Err(SyncError::Incompatible);
    }
    let hs = v1["hs"].as_str().ok_or(SyncError::Bad)?;
    let server_id = v1["id"].as_str().filter(|i| super::valid_id(i) && *i != store.me.id).ok_or(SyncError::Bad)?;
    if let Some(eid) = expected_id {
        if server_id != eid {
            return Err(SyncError::Bad);
        }
    }
    let snonce: [u8; 16] = v1["snonce"].as_str().and_then(unhex).and_then(|b| b.try_into().ok()).ok_or(SyncError::Bad)?;
    let yb: [u8; 32] = v1["yb"].as_str().and_then(unhex).and_then(|b| b.try_into().ok()).ok_or(SyncError::Bad)?;
    let gen = cpace_generator(code, &store.me.id, server_id, &cnonce, &snonce).ok_or(SyncError::Bad)?;
    let ya_scalar = random::<32>().map_err(|_| SyncError::Bad)?;
    let ya = x25519(&ya_scalar, &gen).ok_or(SyncError::Bad)?;
    let shared_k = x25519(&ya_scalar, &yb).ok_or(SyncError::Bad)?;
    let (client_confirm, expected_server_confirm, peer_key) =
        cpace_derive(&store.me.id, server_id, &cnonce, &snonce, &ya, &yb, &shared_k);

    let finish_req = json!({
        "v": 2,
        "hs": hs,
        "ya": hex(&ya),
        "confirm": hex(&client_confirm),
    });
    let (st2, v2) = pair_http_json(addr, "/pair/v2/finish", &finish_req)?;
    if st2 == 426 {
        return Err(SyncError::Incompatible);
    }
    if st2 != 200 {
        return Err(if st2 == 403 { SyncError::Unpaired } else { SyncError::Bad });
    }
    let server_confirm: [u8; 32] =
        v2["confirm"].as_str().and_then(unhex).and_then(|b| b.try_into().ok()).ok_or(SyncError::Bad)?;
    if !eq_ct(&server_confirm, &expected_server_confirm) {
        return Err(SyncError::Bad);
    }

    let peer = Peer {
        id: server_id.to_string(),
        name: clean_name(v1["name"].as_str().unwrap_or("")),
        addr: addr.to_string(),
        key: peer_key,
        proto: PROTO_VERSION,
    };
    peers.put(peer.clone());
    peers.save(&store.dir).map_err(|_| SyncError::Bad)?;
    Ok(peer)
}

pub fn sync_with(store: &Store, peer: &Peer, busy: &dyn Fn() -> bool) -> Result<Report, SyncError> {
    // A new list of the games another owner keeps ends this sync, also when it is in at once: what was read and packed
    // before it may hold a game that is no longer Pocket Sync's.
    let list = store.owned_list();
    let blocked = || busy() || !store.open_since(list);
    if blocked() {
        return Err(SyncError::Busy);
    }
    // Legacy v1 plaintext-paired keys are never sent over v2 transport; prompt clean re-pairing.
    if !peer.is_v2() {
        let r = Err(SyncError::Unpaired);
        store.note(|l| l.synced(&peer.id, now_secs(), &r));
        return r;
    }
    let r = sync_once(store, peer, &blocked);
    store.note(|l| l.synced(&peer.id, now_secs(), &r));
    r
}

fn sync_once(store: &Store, peer: &Peer, busy: &dyn Fn() -> bool) -> Result<Report, SyncError> {
    let c = Conn { peer, me: &store.me.id };
    let (st, _, body) = c.call("GET", "/index", b"")?;
    if st != 200 {
        return Err(SyncError::Bad);
    }
    let v: Value = serde_json::from_slice(&body).map_err(|_| SyncError::Bad)?;
    if v["busy"].as_bool() == Some(true) {
        return Err(SyncError::Busy);
    }
    let remote: Vec<Entry> = v["saves"].as_array().map(|a| a.iter().filter_map(Entry::from_json).collect()).unwrap_or_default();
    let local = store.index_checked().ok_or(SyncError::Bad)?;
    if busy() {
        return Err(SyncError::Busy);
    }
    let mut rep = Report::default();
    let steps = plan(&local, &remote);
    let (bulk, single): (Vec<_>, Vec<_>) =
        steps.into_iter().partition(|s| matches!(s.action, Action::Push { .. } | Action::Pull));
    let (pushes, pulls): (Vec<_>, Vec<_>) = bulk.into_iter().partition(|s| matches!(s.action, Action::Push { .. }));
    push_many(store, &c, &pushes, &mut rep, busy)?;
    pull_many(store, &c, &pulls, &mut rep, busy)?;
    for step in single {
        if busy() {
            break;
        }
        let name = step.local.as_ref().or(step.remote.as_ref()).map(|e| e.rel.clone()).unwrap_or_default();
        let res = apply(store, &c, &step);
        match res {
            Ok(()) => match step.action {
                Action::Same { .. } => rep.same += 1,
                Action::Push { .. } => rep.sent.push(name),
                Action::Pull => rep.fetched.push(name),
                Action::Conflict => rep.asked.push(name),
                Action::Offer => rep.offered.push(name),
                Action::Waiting { .. } => rep.waiting += 1,
            },
            Err(SyncError::Busy) => return Err(SyncError::Busy),
            Err(SyncError::Unreachable) => return Err(SyncError::Unreachable),
            Err(_) => rep.failed.push(name),
        }
    }
    Ok(rep)
}

fn push_many(store: &Store, c: &Conn, steps: &[super::Step], rep: &mut Report, busy: &dyn Fn() -> bool) -> Result<(), SyncError> {
    let mut crcs = store.crcs();
    let mut queue: Vec<(Value, Vec<u8>, String)> = Vec::new();
    for s in steps {
        let (Some(l), Action::Push { expect }) = (s.local.as_ref(), &s.action) else { continue };
        let SaveProbe::Present { sha, bytes, .. } = store.probe_save(&l.rel) else {
            rep.failed.push(l.rel.clone());
            continue;
        };
        if sha != l.sha || !crcs.matches_game(&store.layout, &l.rel, l.crc) {
            rep.failed.push(l.rel.clone());
            continue;
        }
        let mut e = l.clone();
        if let Some(r) = s.remote.as_ref() {
            e.rel = r.rel.clone();
        }
        let head = json!({"rel": e.rel, "target": format!("/file?{}", entry_query(&e)), "expect": expect.as_deref().unwrap_or("none"),
                          "size": bytes.len()});
        queue.push((head, bytes, l.rel.clone()));
    }
    let mut start = 0;
    while start < queue.len() {
        if busy() {
            return Err(SyncError::Busy);
        }
        let mut end = start;
        let mut size = 0;
        while end < queue.len() && end - start < MAX_BATCH && (end == start || size + queue[end].1.len() <= BATCH_BYTES) {
            size += queue[end].1.len();
            end += 1;
        }
        let chunk = &queue[start..end];
        let head = json!({"files": chunk.iter().map(|q| q.0.clone()).collect::<Vec<_>>()});
        let parts: Vec<&[u8]> = chunk.iter().map(|q| q.1.as_slice()).collect();
        let (st, _, body) = c.call("POST", "/put-many", &bundle(&head, &parts))?;
        let v: Value = serde_json::from_slice(&body).map_err(|_| SyncError::Bad)?;
        let results = v["results"].as_array().filter(|r| st == 200 && r.len() == chunk.len()).ok_or(SyncError::Bad)?;
        for (q, r) in chunk.iter().zip(results) {
            if r["status"].as_u64() == Some(200) {
                rep.sent.push(q.2.clone());
            } else if r["status"].as_u64() == Some(404) {
                rep.no_place += 1;
            } else {
                rep.failed.push(q.2.clone());
            }
        }
        start = end;
    }
    Ok(())
}

fn pull_many(store: &Store, c: &Conn, steps: &[super::Step], rep: &mut Report, busy: &dyn Fn() -> bool) -> Result<(), SyncError> {
    let mut crcs = store.crcs();
    let wanted: Vec<(&Entry, Option<&Entry>, String)> = steps
        .iter()
        .filter_map(|s| {
            let r = s.remote.as_ref()?;
            let to = match &s.local {
                Some(l) => l.rel.clone(),
                None => r.crc.and_then(|crc| super::target(&store.layout, &mut crcs, &r.system, &r.ext, crc)).unwrap_or_else(|| r.rel.clone()),
            };
            if store.path(&to).is_none() {
                rep.no_place += 1;
                return None;
            }
            Some((r, s.local.as_ref(), to))
        })
        .collect();
    let mut start = 0;
    while start < wanted.len() {
        if busy() {
            return Err(SyncError::Busy);
        }
        let mut end = start;
        let mut size = 0u64;
        while end < wanted.len() && end - start < MAX_BATCH && (end == start || size + wanted[end].0.size <= BATCH_BYTES as u64) {
            size += wanted[end].0.size;
            end += 1;
        }
        let chunk = &wanted[start..end];
        let body = json!({"rels": chunk.iter().map(|w| w.0.rel.clone()).collect::<Vec<_>>()}).to_string();
        let (st, _, answer) = c.call("POST", "/get-many", body.as_bytes())?;
        let (head, parts) = unbundle(&answer).filter(|_| st == 200).ok_or(SyncError::Bad)?;
        let files = head["files"].as_array().filter(|f| f.len() == chunk.len()).ok_or(SyncError::Bad)?.clone();
        let mut closed = Vec::new();
        let mut restore_blocked = false;
        store.versions(|vs| {
            if store.sync_blocked() {
                restore_blocked = true;
                return;
            }
            for ((r, l, to), (f, bytes)) in chunk.iter().zip(files.iter().zip(&parts)) {
                let fits = f["found"].as_bool() == Some(true) && sha256_hex(bytes) == r.sha;
                let before = vs.0.get(to).cloned();
                let vv_ok = match (l, &before) {
                    (Some(l), Some(b)) => b.vv == l.vv && super::le(&b.vv, &r.vv),
                    (None, _) => true,
                    (Some(_), None) => false,
                };
                if !fits || !vv_ok || !crcs.matches_game(&store.layout, to, r.crc.or_else(|| l.and_then(|e| e.crc))) {
                    rep.failed.push(to.clone());
                    continue;
                }
                let mtime = f["mtime"].as_u64().unwrap_or(r.mtime);
                let Some(_game) = store.hold_game(to) else {
                    rep.failed.push(to.clone());
                    continue;
                };
                let write_ok = match (l, store.probe_save(to)) {
                    (None, SaveProbe::Missing) => {
                        !super::collides(&store.layout, to) && store.write_new_no_replace(to, bytes, mtime).unwrap_or(false)
                    }
                    (Some(l), SaveProbe::Present { sha, bytes: old, .. }) if sha == l.sha => {
                        store.replace_with_verified_backup(to, &old, bytes, mtime).is_ok()
                    }
                    _ => false,
                };
                if !write_ok {
                    rep.failed.push(to.clone());
                    continue;
                }
                let rec = received(before.as_ref(), r);
                if answered(before.as_ref(), &rec) {
                    closed.push(to.clone());
                }
                vs.0.insert(to.clone(), rec);
                rep.fetched.push(to.clone());
            }
        });
        if restore_blocked {
            return Err(SyncError::Busy);
        }
        for rel in closed {
            store.clear_copies(&rel);
        }
        start = end;
    }
    store.keep_crcs(&crcs);
    Ok(())
}

fn apply(store: &Store, c: &Conn, step: &super::Step) -> Result<(), SyncError> {
    let (l, r) = (step.local.as_ref(), step.remote.as_ref());
    match &step.action {
        Action::Waiting { .. } => Ok(()),
        Action::Same { .. } => {
            let (l, r) = (l.ok_or(SyncError::Bad)?, r.ok_or(SyncError::Bad)?);
            let differs = l.vv != r.vv || l.marks != r.marks || l.asking.is_some() || r.asking.is_some();
            if !differs {
                return Ok(());
            }
            if store.sync_blocked() {
                return Err(SyncError::Busy);
            }
            let closed = store
                .versions(|vs| {
                    if store.sync_blocked() {
                        return None;
                    }
                    let rec = vs.0.get_mut(&l.rel).filter(|x| x.sha == l.sha)?;
                    let before = rec.clone();
                    same(rec, r);
                    Some(answered(Some(&before), rec))
                })
                .flatten();
            if store.sync_blocked() {
                return Err(SyncError::Busy);
            }
            if closed == Some(true) {
                store.clear_copies(&l.rel);
            }
            let body = json!({"rel": r.rel, "entry": l.to_json()}).to_string();
            let (st, _, _) = c.call("POST", "/same", body.as_bytes())?;
            if st == 200 { Ok(()) } else { Err(SyncError::Bad) }
        }
        Action::Push { expect } => {
            let l = l.ok_or(SyncError::Bad)?;
            let SaveProbe::Present { sha, bytes, .. } = store.probe_save(&l.rel) else {
                return Err(SyncError::Bad);
            };
            if sha != l.sha {
                return Err(SyncError::Bad);
            }
            if !store.crcs().matches_game(&store.layout, &l.rel, l.crc) { return Err(SyncError::Bad); }
            let mut e = l.clone();
            if let Some(r) = r {
                e.rel = r.rel.clone();
            }
            let t = format!("/file?{}&expect={}", entry_query(&e), expect.as_deref().unwrap_or("none"));
            match c.call("PUT", &t, &bytes)?.0 {
                200 => Ok(()),
                _ => Err(SyncError::Bad),
            }
        }
        Action::Pull => {
            let r = r.ok_or(SyncError::Bad)?;
            let mut crcs = store.crcs();
            let to = match l {
                Some(l) => l.rel.clone(),
                None => r
                    .crc
                    .and_then(|crc| super::target(&store.layout, &mut crcs, &r.system, &r.ext, crc))
                    .unwrap_or_else(|| r.rel.clone()),
            };
            let (st, h, bytes) = c.call("GET", &format!("/file?rel={}", pct_encode(&r.rel)), b"")?;
            if st != 200 || sha256_hex(&bytes) != r.sha {
                return Err(SyncError::Bad);
            }
            let mtime = h.get("x-pocket-mtime").and_then(|m| m.parse().ok()).unwrap_or(r.mtime);
            let closed = store
                .versions(|vs| {
                    let before = vs.0.get(&to).cloned();
                    let vv_ok = match (l, &before) {
                        (Some(l), Some(b)) => b.vv == l.vv && super::le(&b.vv, &r.vv),
                        (None, _) => true,
                        (Some(_), None) => false,
                    };
                    if store.sync_blocked()
                        || !vv_ok
                        || !crcs.matches_game(&store.layout, &to, r.crc.or_else(|| l.and_then(|e| e.crc)))
                    {
                        return None;
                    }
                    let _game = store.hold_game(&to)?;
                    let write_ok = match (l, store.probe_save(&to)) {
                        (None, SaveProbe::Missing) => {
                            !super::collides(&store.layout, &to) && store.write_new_no_replace(&to, &bytes, mtime).unwrap_or(false)
                        }
                        (Some(l), SaveProbe::Present { sha, bytes: old, .. }) if sha == l.sha => {
                            store.replace_with_verified_backup(&to, &old, &bytes, mtime).is_ok()
                        }
                        _ => false,
                    };
                    if !write_ok {
                        return None;
                    }
                    let rec = received(before.as_ref(), r);
                    let closed = answered(before.as_ref(), &rec);
                    vs.0.insert(to.clone(), rec);
                    Some(closed)
                })
                .flatten()
                .ok_or(SyncError::Bad)?;
            if closed {
                store.clear_copies(&to);
            }
            Ok(())
        }
        Action::Conflict => {
            let (l, r) = (l.ok_or(SyncError::Bad)?, r.ok_or(SyncError::Bad)?);
            let (st, h, bytes) = c.call("GET", &format!("/file?rel={}", pct_encode(&r.rel)), b"")?;
            if st != 200 || sha256_hex(&bytes) != r.sha {
                return Err(SyncError::Bad);
            }
            let mtime = h.get("x-pocket-mtime").and_then(|m| m.parse().ok()).unwrap_or(r.mtime);
            let whole = store
                .versions(|vs| {
                    let _game = store.hold_game(&l.rel)?;
                    if store.sync_blocked() || store.sha_now(&l.rel).as_deref() != Some(l.sha.as_str()) {
                        return None;
                    }
                    store.add_copy(&l.rel, &bytes, mtime, &c.peer.id).ok()?;
                    let (rec, whole) = conflict_found(vs.0.get(&l.rel), l, r);
                    vs.0.insert(l.rel.clone(), rec);
                    Some(whole)
                })
                .flatten()
                .ok_or(SyncError::Bad)?;
            let body = json!({"rel": r.rel, "sha": r.sha, "q": vv_str(&whole)}).to_string();
            let (st, _, _) = c.call("POST", "/mark", body.as_bytes())?;
            if st == 200 { Ok(()) } else { Err(SyncError::Bad) }
        }
        Action::Offer => {
            let (l, r) = (l.ok_or(SyncError::Bad)?, r.ok_or(SyncError::Bad)?);
            let SaveProbe::Present { sha, bytes, .. } = store.probe_save(&l.rel) else {
                return Err(SyncError::Bad);
            };
            if sha != l.sha {
                return Err(SyncError::Bad);
            }
            if store.sync_blocked() {
                return Err(SyncError::Busy);
            }
            let mut e = l.clone();
            e.rel = r.rel.clone();
            let (st, _, body) = c.call("POST", &format!("/offer?{}", entry_query(&e)), &bytes)?;
            let whole = (st == 200).then(|| std::str::from_utf8(&body).ok().and_then(vv_parse)).flatten().ok_or(SyncError::Bad)?;
            store.versions(|vs| {
                if store.sync_blocked() {
                    return;
                }
                if let Some(rec) = vs.0.get_mut(&l.rel) {
                    mark(rec, &l.sha, &whole);
                }
            });
            Ok(())
        }
    }
}

// ---------------------------------------------------------------------------------------------------------------
// Finding Pockets on the Wi-Fi (bounded & set-deduplicated).

/// A Pocket that answered "who is there?".
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Found {
    pub id: String,
    pub name: String,
    pub addr: SocketAddr,
    /// It shows a pairing code right now.
    pub pairing: bool,
    /// Protocol version advertised by this Pocket (`1` for legacy peers without `"proto"`, `2` for CPace/AEAD v2).
    pub proto: u8,
}

impl Found {
    /// True when this Pocket speaks the same Pocket Sync protocol version as this device.
    pub fn compatible(&self) -> bool {
        self.proto == PROTO_VERSION
    }
}

pub fn answer_discovery(sock: UdpSocket, svc: Arc<Service>, stop: Arc<AtomicBool>) {
    let _ = sock.set_read_timeout(Some(Duration::from_millis(300)));
    let mut buf = [0u8; 64];
    while !stop.load(Ordering::Relaxed) {
        let Ok((n, from)) = sock.recv_from(&mut buf) else { continue };
        if &buf[..n] != DISCOVERY_ASK || !peer_allowed(from.ip()) {
            continue;
        }
        let pairing = svc.pairing.lock().map(|p| p.as_ref().is_some_and(|p| !p.expired(Instant::now()))).unwrap_or(false);
        let me = &svc.store.me;
        let answer = json!({
            "pocket-sync": PROTO_VERSION,
            "proto": PROTO_VERSION,
            "id": me.id,
            "name": me.name,
            "port": svc.port,
            "pairing": pairing,
        })
        .to_string();
        let _ = sock.send_to(answer.as_bytes(), from);
    }
}

pub fn discover(to: SocketAddr, wait: Duration) -> Vec<Found> {
    discover_at(&[to], wait)
}

pub fn discover_at(to: &[SocketAddr], wait: Duration) -> Vec<Found> {
    let Ok(sock) = UdpSocket::bind(("0.0.0.0", 0)) else { return Vec::new() };
    let _ = sock.set_broadcast(true);
    let _ = sock.set_read_timeout(Some(Duration::from_millis(100)));
    let sent = to.iter().filter(|a| sock.send_to(DISCOVERY_ASK, a).is_ok()).count();
    if sent == 0 {
        return Vec::new();
    }
    let until = Instant::now() + wait;
    let mut out: Vec<Found> = Vec::new();
    let mut seen: HashSet<String> = HashSet::new();
    let mut buf = [0u8; 512];
    while Instant::now() < until && out.len() < MAX_DISCOVERED {
        let Ok((n, from)) = sock.recv_from(&mut buf) else { continue };
        if !peer_allowed(from.ip()) {
            continue;
        }
        let Ok(v) = serde_json::from_slice::<Value>(&buf[..n]) else { continue };
        let (Some(id), Some(port)) = (v["id"].as_str(), v["port"].as_u64().and_then(|p| u16::try_from(p).ok())) else { continue };
        let Some(magic_v) = v["pocket-sync"].as_u64().filter(|&n| n >= 1) else { continue };
        if !super::valid_id(id) || !seen.insert(id.to_string()) {
            continue;
        }
        let proto = v["proto"].as_u64().unwrap_or(magic_v).min(u8::MAX as u64) as u8;
        out.push(Found {
            id: id.to_string(),
            name: clean_name(v["name"].as_str().unwrap_or("")),
            addr: SocketAddr::new(from.ip(), port),
            pairing: v["pairing"].as_bool().unwrap_or(false),
            proto,
        });
    }
    out
}

#[cfg(test)]
#[path = "net_tests.rs"]
mod tests;

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}
