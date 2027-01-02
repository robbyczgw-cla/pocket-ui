//! ScreenScraper on the mini: photos of the games' real spines, front covers for the games the libretro collection
//! had none for, and the consoles' logos for Home's books. The big pocket-ui's own client does the work (`pocket_ui::screenscraper`: its rules and pace, the day's
//! counts, its index, its folders `<data>/boxsides/<system>/` and `<data>/covers/<system>/`, so a card moved to a big
//! handheld keeps what came); here is only its way to the server: HTTPS without curl (the Miyoo has none), as `boxart`.
//!
//! Only while Wi-Fi is up and only after the libretro run: with Wi-Fi off, on a handheld without it, switched off in
//! Settings or in a build without pocket-ui's ScreenScraper id, nothing is started, asked or written. One thread at the
//! lowest priority, paused while the insert scene runs, stopped when a game starts. The account is optional: the
//! big pocket-ui's login file (`<data>/screenscraper/login`) or, easier to write on a computer,
//! `<data>/screenscraper.json` (`{"user": "...", "password": "..."}`); without one ScreenScraper's guest quota.

use std::collections::{BTreeMap, VecDeque};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

use pocket_ui::romm::Fetched;
use pocket_ui::romm_net::{Answer, Net};
use pocket_ui::screenscraper::{self as sc, Face};
use sha2::{Digest, Sha256};

/// The largest answer kept in memory (a `jeuInfos` answer is 5 to 40 KB).
const MAX_ANSWER: u64 = 1 << 20;

/// The account file written on a computer (`<data>/screenscraper.json`).
pub const ACCOUNT_FILE: &str = "screenscraper.json";

/// Persistent cache of recent ScreenScraper misses (`<data>/scraper-miss.txt`), so games that returned no picture are
/// not re-hashed and re-queried after every game exit.
pub const MISS_FILE: &str = "scraper-miss.txt";

/// How long a ScreenScraper miss stays cached before retrying (24 hours).
pub const MISS_TTL_SECS: u64 = 86_400;

/// The player's account: the big pocket-ui's login file, else `screenscraper.json`. Never logged.
pub fn account(data_dir: &Path) -> Option<sc::Login> {
    if let Some(l) = sc::login(data_dir) {
        return Some(l);
    }
    let text = std::fs::read_to_string(data_dir.join(ACCOUNT_FILE)).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    let user = v.get("user").and_then(|u| u.as_str()).unwrap_or_default().trim().to_string();
    let password = v.get("password").and_then(|p| p.as_str()).unwrap_or_default().to_string();
    (!user.is_empty() && !password.is_empty() && !user.contains('\n') && !password.contains('\n')).then_some(sc::Login { user, password })
}

/// ScreenScraper over HTTPS (ureq with rustls, as `boxart::Https`).
pub struct Https {
    agent: ureq::Agent,
}

impl Https {
    pub fn new() -> Self {
        let agent = ureq::AgentBuilder::new()
            .timeout_connect(std::time::Duration::from_secs(10))
            .timeout_read(std::time::Duration::from_secs(30))
            .user_agent(concat!("pocket-ui-mini/", env!("CARGO_PKG_VERSION")))
            .build();
        Https { agent }
    }
}

impl Net for Https {
    fn call(&self, method: &str, url: &str, token: Option<&str>, json: Option<&str>) -> Answer {
        let mut req = self.agent.request(method, url);
        if let Some(t) = token {
            req = req.set("Authorization", &format!("Bearer {t}"));
        }
        let sent = match json {
            Some(j) => req.set("Content-Type", "application/json").send_string(j),
            None => req.call(),
        };
        let resp = match sent {
            Ok(r) => r,
            Err(ureq::Error::Status(_, r)) => r,
            // The address carries the ids: never logged, only that there was no answer.
            Err(_) => return Answer::none(),
        };
        let status = resp.status();
        let mut body = Vec::new();
        match resp.into_reader().take(MAX_ANSWER + 1).read_to_end(&mut body) {
            Ok(_) if body.len() as u64 <= MAX_ANSWER => Answer { status, body },
            _ => Answer::none(),
        }
    }

    fn fetch(&self, url: &str, token: &str, part: &Path, size: u64, stop: &AtomicBool, progress: &(dyn Fn(u64) + Sync)) -> Fetched {
        let have = std::fs::metadata(part).map_or(0, |m| m.len());
        let mut req = self.agent.get(url);
        if !token.is_empty() {
            req = req.set("Authorization", &format!("Bearer {token}"));
        }
        if have > 0 {
            req = req.set("Range", &format!("bytes={have}-"));
        }
        let resp = match req.call() {
            Ok(r) => r,
            Err(ureq::Error::Status(code, _)) => return Fetched::Status(code),
            Err(_) => return Fetched::Unreachable,
        };
        let status = resp.status();
        if status != 200 && status != 206 {
            return Fetched::Status(status);
        }
        let opened = if status == 206 { std::fs::OpenOptions::new().append(true).open(part) } else { std::fs::File::create(part) };
        let Ok(mut file) = opened else { return Fetched::CantWrite };
        let mut len = if status == 206 { have } else { 0 };
        let mut r = resp.into_reader();
        let mut buf = vec![0u8; 16 * 1024];
        loop {
            if stop.load(Relaxed) {
                return Fetched::Stopped;
            }
            let n = match r.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(_) => return Fetched::Broke,
            };
            if let Err(e) = file.write_all(&buf[..n]) {
                return if e.raw_os_error() == Some(libc::ENOSPC) { Fetched::NoSpace } else { Fetched::CantWrite };
            }
            len += n as u64;
            if size > 0 && len > size {
                // Bigger than any picture asked for: not kept.
                return Fetched::Broke;
            }
            progress(len);
        }
        if file.sync_all().is_err() {
            return Fetched::CantWrite;
        }
        Fetched::Done
    }
}

/// Answers from a folder instead of the server (`POCKET_MINI_SCREENSCRAPER_REPLAY=<dir>`, the sims): a game's
/// `jeuInfos` from `games/<file name>.json`, else `jeuInfos.json`; a picture from `<media type>/<game id>.png`, else
/// `<media type>.png` (`box-2D-side`, `box-2D`); a console's logo from `systems/<system id>/<media type>(<region>).png`,
/// else "none", as the server says it; `ssuserInfos.json` for an account. Nothing leaves the handheld.
pub struct Replay(pub PathBuf);

/// A query value as it was before the address was made (`%28` → `(`).
fn unescape(v: &str) -> String {
    let b = v.as_bytes();
    let mut out = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        match (b[i], b.get(i + 1..i + 3).and_then(|h| std::str::from_utf8(h).ok()).and_then(|h| u8::from_str_radix(h, 16).ok())) {
            (b'%', Some(c)) => {
                out.push(c);
                i += 3;
            }
            (b'+', _) => {
                out.push(b' ');
                i += 1;
            }
            (c, _) => {
                out.push(c);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

impl Replay {
    fn param(url: &str, key: &str) -> Option<String> {
        url.split(['?', '&']).find_map(|p| p.strip_prefix(key).and_then(|v| v.strip_prefix('='))).map(unescape)
    }

    fn file_for(&self, url: &str) -> Option<PathBuf> {
        let first = |names: Vec<String>| names.into_iter().map(|n| self.0.join(n)).find(|p| p.is_file());
        if url.contains("jeuInfos.php") {
            let own = Self::param(url, "romnom").map(|n| format!("games/{n}.json"));
            first(own.into_iter().chain(std::iter::once("jeuInfos.json".to_string())).collect())
        } else if url.contains("ssuserInfos.php") {
            first(vec!["ssuserInfos.json".to_string()])
        } else if url.contains("mediaJeu.php") {
            let media = Self::param(url, "media")?;
            let kind = media.split('(').next().unwrap_or(&media).to_string();
            let own = Self::param(url, "jeuid").map(|id| format!("{kind}/{id}.png"));
            first(own.into_iter().chain(std::iter::once(format!("{kind}.png"))).collect())
        } else if url.contains("mediaSysteme.php") {
            let (id, media) = (Self::param(url, "systemeid")?, Self::param(url, "media")?);
            first(vec![format!("systems/{id}/{media}.png")])
        } else {
            None
        }
    }
}

/// What the server sends, with status 200, for a console's picture it doesn't have.
const NO_MEDIA: &[u8] = b"NOMEDIA";

impl Net for Replay {
    fn call(&self, _method: &str, url: &str, _token: Option<&str>, _json: Option<&str>) -> Answer {
        match self.file_for(url).and_then(|f| std::fs::read(f).ok()) {
            Some(body) => Answer { status: 200, body },
            None => Answer { status: 404, body: Vec::new() },
        }
    }

    fn fetch(&self, url: &str, _token: &str, part: &Path, _size: u64, _stop: &AtomicBool, _progress: &(dyn Fn(u64) + Sync)) -> Fetched {
        match self.file_for(url) {
            Some(f) => match std::fs::copy(f, part) {
                Ok(_) => Fetched::Done,
                Err(_) => Fetched::CantWrite,
            },
            None if url.contains("mediaSysteme.php") => match std::fs::write(part, NO_MEDIA) {
                Ok(()) => Fetched::Done,
                Err(_) => Fetched::CantWrite,
            },
            None => Fetched::Status(404),
        }
    }
}

/// Where a run is, for Settings.
#[derive(Clone, Debug, PartialEq)]
pub enum State {
    Idle,
    /// Games wait for Wi-Fi.
    NoWifi,
    Working { done: usize, total: usize, pictures: usize },
    /// Every game looked at: pictures saved.
    Done { pictures: usize },
    /// Stopped (a game started, switched off): the next run goes on.
    Stopped { pictures: usize },
    /// ScreenScraper ended it (its day's quota, a wrong password, no answer): the player's line.
    Refused(&'static str),
}

/// The games one run looks at: spines for `spines`, front covers for `covers`, scanned retail box backs for `backs`,
/// and back-of-box screenshots for `shots`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Todo {
    pub spines: Vec<(String, PathBuf)>,
    pub covers: Vec<(String, PathBuf)>,
    pub backs: Vec<(String, PathBuf)>,
    pub shots: Vec<(String, PathBuf)>,
}

impl Todo {
    pub fn is_empty(&self) -> bool {
        self.spines.is_empty() && self.covers.is_empty() && self.backs.is_empty() && self.shots.is_empty()
    }
}

/// Privacy-safe tag separating guest misses from signed-in account misses (adding or changing an account retries
/// immediately without storing any credential).
fn auth_tag(login: Option<&sc::Login>) -> String {
    match login {
        None => "guest".to_string(),
        Some(l) => {
            let h = Sha256::digest(l.user.as_bytes());
            format!("acct-{:02x}{:02x}{:02x}{:02x}", h[0], h[1], h[2], h[3])
        }
    }
}

fn face_code(face: Face) -> &'static str {
    match face {
        Face::BoxSide => "spine",
        Face::Cover => "cover",
        Face::BoxBack => "back",
        Face::Snap => "snap",
        Face::Title => "title",
        _ => "other",
    }
}

fn rom_size(rom: &Path) -> u64 {
    std::fs::metadata(rom).map_or(0, |m| m.len())
}

fn now_secs() -> u64 {
    pocket_ui::play_time::now_secs()
}

fn entry_fresh(ts: u64, now: u64) -> bool {
    ts <= now.saturating_add(3600) && now.saturating_sub(ts) < MISS_TTL_SECS
}

#[derive(Default)]
struct MissCache {
    /// `(auth_tag, face_code, system, rom_path) -> (file_size, timestamp_secs)`
    entries: BTreeMap<(String, String, String, PathBuf), (u64, u64)>,
}

impl MissCache {
    fn load(data_dir: &Path, now: u64) -> Self {
        let mut entries = BTreeMap::new();
        let Ok(text) = std::fs::read_to_string(data_dir.join(MISS_FILE)) else {
            return Self { entries };
        };
        for line in text.lines() {
            let mut it = line.splitn(6, '\t');
            let (Some(auth), Some(face), Some(sys), Some(size), Some(ts), Some(path)) = (it.next(), it.next(), it.next(), it.next(), it.next(), it.next()) else {
                continue;
            };
            let (Ok(size), Ok(ts)) = (size.parse::<u64>(), ts.parse::<u64>()) else {
                continue;
            };
            if entry_fresh(ts, now) {
                entries.insert((auth.to_string(), face.to_string(), sys.to_string(), PathBuf::from(path)), (size, ts));
            }
        }
        Self { entries }
    }

    fn is_missed(&self, auth: &str, face: Face, sys: &str, rom: &Path, now: u64) -> bool {
        let key = (auth.to_string(), face_code(face).to_string(), sys.to_string(), rom.to_path_buf());
        let Some(&(size, ts)) = self.entries.get(&key) else {
            return false;
        };
        entry_fresh(ts, now) && rom_size(rom) == size
    }

    fn record(&mut self, auth: &str, face: Face, sys: &str, rom: &Path, now: u64) {
        let key = (auth.to_string(), face_code(face).to_string(), sys.to_string(), rom.to_path_buf());
        self.entries.insert(key, (rom_size(rom), now));
    }

    fn remove(&mut self, auth: &str, face: Face, sys: &str, rom: &Path) {
        let key = (auth.to_string(), face_code(face).to_string(), sys.to_string(), rom.to_path_buf());
        self.entries.remove(&key);
    }

    fn save(&self, data_dir: &Path, now: u64) {
        let mut out = String::new();
        for ((auth, face, sys, path), &(size, ts)) in &self.entries {
            if entry_fresh(ts, now) {
                out.push_str(&format!("{auth}\t{face}\t{sys}\t{size}\t{ts}\t{}\n", path.display()));
            }
        }
        if std::fs::create_dir_all(data_dir).is_err() {
            return;
        }
        let dest = data_dir.join(MISS_FILE);
        let tmp = data_dir.join(format!("{MISS_FILE}.tmp"));
        if std::fs::write(&tmp, out.as_bytes()).is_ok() {
            let _ = std::fs::rename(&tmp, &dest);
        }
    }
}

/// Clears the cached ScreenScraper misses (e.g. when the player switches ScreenScraper back on in Settings).
pub fn clear_misses(data_dir: &Path) {
    let _ = std::fs::remove_file(data_dir.join(MISS_FILE));
}

/// The games of `games` (system, ROM, has a spine photo, has a cover) that ScreenScraper may help: a system it has an
/// id for, a spine or a cover missing, not already in ScreenScraper's folders and not a recent cached miss.
pub fn todo(data_dir: &Path, games: &[(String, PathBuf, bool, bool)]) -> Todo {
    todo_at(data_dir, games, now_secs())
}

/// Like [`todo`], evaluated at Unix timestamp `now` (for deterministic expiry tests).
pub fn todo_at(data_dir: &Path, games: &[(String, PathBuf, bool, bool)], now: u64) -> Todo {
    let auth = auth_tag(account(data_dir).as_ref());
    let misses = MissCache::load(data_dir, now);
    let mut t = Todo::default();
    for (sys, rom, has_spine, has_cover) in games {
        if sc::system_id(sys).is_none() {
            continue;
        }
        if !has_spine && !sc::path(data_dir, Face::BoxSide, sys, rom).exists() && !misses.is_missed(&auth, Face::BoxSide, sys, rom, now) {
            t.spines.push((sys.clone(), rom.clone()));
        }
        if !has_cover && !sc::path(data_dir, Face::Cover, sys, rom).exists() && !misses.is_missed(&auth, Face::Cover, sys, rom, now) {
            t.covers.push((sys.clone(), rom.clone()));
        }
        if !crate::meta::has_cached_back(data_dir, sys, rom) && !misses.is_missed(&auth, Face::BoxBack, sys, rom, now) {
            t.backs.push((sys.clone(), rom.clone()));
        }
        if !crate::meta::has_cached_shot(data_dir, sys, rom) && !misses.is_missed(&auth, Face::Snap, sys, rom, now) {
            t.shots.push((sys.clone(), rom.clone()));
        }
    }
    t
}

/// Exports compact `<data>/meta/<sys>/<stem>.txt` from ScreenScraper's `facts` JSON written by `sc::run_until` (0 extra
/// requests).
fn export_meta_snippets(data_dir: &Path, games: &[(String, PathBuf)]) {
    for (sys, rom) in games {
        if !crate::meta::meta_path(data_dir, sys, rom).is_file() {
            let _ = crate::meta::export_from_facts(data_dir, sys, rom, "en");
        }
    }
}

/// Returns `true` when ScreenScraper's index recorded `rom` as `Entry::Missing` (unknown), so later passes in the
/// same run skip redundant lookups without misclassifying known games that simply have no `facts` JSON.
fn indexed_missing(data_dir: &Path, indexes: &mut std::collections::HashMap<String, sc::Index>, sys: &str, rom: &Path) -> bool {
    let Some(stem) = rom.file_stem().and_then(|s| s.to_str()) else { return false };
    let Some(id) = sc::identity(sys, rom, None) else { return false };
    let idx = indexes.entry(sys.to_string()).or_insert_with(|| sc::Index::load(data_dir, sys));
    matches!(idx.get(stem, &id), Some(sc::Entry::Missing))
}

/// Scales a freshly downloaded `box-2D-back` scan down to `<= 400 x 520` into `<data>/backs/<sys>/<stem>.png`
/// and drops the full-resolution source file immediately so the card stays light.
fn finalize_back(data_dir: &Path, sys: &str, rom: &Path) -> bool {
    let raw = sc::path(data_dir, Face::BoxBack, sys, rom);
    if !raw.is_file() {
        return false;
    }
    let dst = crate::meta::back_path(data_dir, sys, rom);
    let ok = crate::meta::save_scaled_back(&raw, &dst);
    let _ = std::fs::remove_file(&raw);
    ok
}

/// Scales a freshly downloaded `ss`/`sstitle` screenshot down to `<= 320 x 240` into `<data>/shots/<sys>/<stem>.png`
/// and drops the full-resolution source file so the card stays light.
fn finalize_shot(data_dir: &Path, face: Face, sys: &str, rom: &Path) -> bool {
    let raw = sc::path(data_dir, face, sys, rom);
    if !raw.is_file() {
        return false;
    }
    let dst = crate::meta::shot_path(data_dir, sys, rom);
    if crate::meta::save_scaled_shot(&raw, &dst) {
        let _ = std::fs::remove_file(&raw);
        true
    } else {
        true
    }
}

/// One run: spines first (what the shelf shows most), then missing covers, then scanned retail box backs
/// (`box-2D-back`), then back-of-box screenshots (`ss`, falling back to `sstitle`). `got` is called for every picture
/// saved; compact meta snippets and box backs reuse the same `jeuInfos` response with zero extra lookup requests.
pub fn run(net: &dyn Net, base: &str, dev: sc::Dev, login: Option<sc::Login>, data_dir: &Path, todo: &Todo, got: &dyn Fn(Face, &str, &Path), progress: &dyn Fn(State), stop: &(dyn Fn() -> bool + Sync)) -> State {
    let auth = auth_tag(login.as_ref());
    let clock = sc::RealClock::new();
    let Some(mut client) = sc::Client::new(net, &clock, base, dev, login) else { return State::Refused(sc::Refusal::Unreachable.message()) };
    let total = todo.spines.len() + todo.covers.len() + todo.backs.len() + todo.shots.len();
    let mut pictures = 0;
    let mut offset = 0;
    let mut misses = MissCache::load(data_dir, now_secs());
    let mut misses_dirty = false;
    // Games that ScreenScraper did not recognize in an earlier pass (no picture and no saved `facts` JSON): skip
    // re-asking the server for their covers or shots in the same run and cache their misses directly.
    let mut unknown_in_run: std::collections::HashSet<(String, PathBuf)> = std::collections::HashSet::new();
    for (face, games) in [(Face::BoxSide, &todo.spines), (Face::Cover, &todo.covers)] {
        if games.is_empty() {
            continue;
        }
        let ask: Vec<(String, PathBuf)> = games.iter().filter(|k| !unknown_in_run.contains(*k)).cloned().collect();
        if ask.is_empty() {
            let now = now_secs();
            for (s, rom) in games {
                misses.record(&auth, face, s, rom, now);
                misses_dirty = true;
            }
            if misses_dirty {
                misses.save(data_dir, now);
                misses_dirty = false;
            }
            offset += games.len();
            continue;
        }
        // What was there before the run: what is there after it came from it.
        let before: Vec<bool> = ask.iter().map(|(s, r)| sc::path(data_dir, face, s, r).exists()).collect();
        let at = offset;
        let r = sc::run_until(&mut client, data_dir, &ask, &[face], &|p| progress(State::Working { done: at + p.done, total, pictures: pictures + p.pictures }), stop);
        export_meta_snippets(data_dir, &ask);
        let now = now_secs();
        let mut pass_indexes = std::collections::HashMap::new();
        for ((s, rom), was) in ask.iter().zip(before) {
            let exists = sc::path(data_dir, face, s, rom).exists();
            if !was && exists {
                got(face, s, rom);
                misses.remove(&auth, face, s, rom);
                misses_dirty = true;
            } else if r.ended == sc::Ended::Done && !exists {
                misses.record(&auth, face, s, rom, now);
                misses_dirty = true;
                if indexed_missing(data_dir, &mut pass_indexes, s, rom) {
                    unknown_in_run.insert((s.clone(), rom.clone()));
                }
            }
        }
        if r.ended == sc::Ended::Done {
            for (s, rom) in games {
                if unknown_in_run.contains(&(s.clone(), rom.clone())) && !sc::path(data_dir, face, s, rom).exists() {
                    misses.record(&auth, face, s, rom, now);
                    misses_dirty = true;
                }
            }
        }
        if misses_dirty {
            misses.save(data_dir, now);
            misses_dirty = false;
        }
        pictures += r.pictures;
        offset += games.len();
        match r.ended {
            sc::Ended::Done => {}
            sc::Ended::Stopped => return State::Stopped { pictures },
            sc::Ended::Refused(why) => return State::Refused(why.message()),
        }
    }
    if !todo.backs.is_empty() {
        let games = &todo.backs;
        let ask: Vec<(String, PathBuf)> = games.iter().filter(|k| !unknown_in_run.contains(*k)).cloned().collect();
        if ask.is_empty() {
            let now = now_secs();
            for (s, rom) in games {
                if !crate::meta::has_cached_back(data_dir, s, rom) {
                    misses.record(&auth, Face::BoxBack, s, rom, now);
                    misses_dirty = true;
                }
            }
            if misses_dirty {
                misses.save(data_dir, now);
                misses_dirty = false;
            }
            offset += games.len();
        } else {
            let before: Vec<bool> = ask.iter().map(|(s, r)| crate::meta::has_cached_back(data_dir, s, r)).collect();
            let at = offset;
            let r = sc::run_until(&mut client, data_dir, &ask, &[Face::BoxBack], &|p| progress(State::Working { done: at + p.done, total, pictures: pictures + p.pictures }), stop);
            export_meta_snippets(data_dir, &ask);
            let now = now_secs();
            let mut pass_indexes = std::collections::HashMap::new();
            for ((s, rom), was) in ask.iter().zip(before) {
                if !was && finalize_back(data_dir, s, rom) {
                    got(Face::BoxBack, s, rom);
                    misses.remove(&auth, Face::BoxBack, s, rom);
                    misses_dirty = true;
                } else if r.ended == sc::Ended::Done && !crate::meta::has_cached_back(data_dir, s, rom) {
                    misses.record(&auth, Face::BoxBack, s, rom, now);
                    misses_dirty = true;
                    if indexed_missing(data_dir, &mut pass_indexes, s, rom) {
                        unknown_in_run.insert((s.clone(), rom.clone()));
                    }
                }
            }
            if r.ended == sc::Ended::Done {
                for (s, rom) in games {
                    if unknown_in_run.contains(&(s.clone(), rom.clone())) && !crate::meta::has_cached_back(data_dir, s, rom) {
                        misses.record(&auth, Face::BoxBack, s, rom, now);
                        misses_dirty = true;
                    }
                }
            }
            if misses_dirty {
                misses.save(data_dir, now);
                misses_dirty = false;
            }
            pictures += r.pictures;
            offset += games.len();
            match r.ended {
                sc::Ended::Done => {}
                sc::Ended::Stopped => return State::Stopped { pictures },
                sc::Ended::Refused(why) => return State::Refused(why.message()),
            }
        }
    }
    if !todo.shots.is_empty() {
        let games = &todo.shots;
        let ask: Vec<(String, PathBuf)> = games.iter().filter(|k| !unknown_in_run.contains(*k)).cloned().collect();
        if ask.is_empty() {
            let now = now_secs();
            for (s, rom) in games {
                if !crate::meta::has_cached_shot(data_dir, s, rom) {
                    misses.record(&auth, Face::Snap, s, rom, now);
                    misses_dirty = true;
                }
            }
            if misses_dirty {
                misses.save(data_dir, now);
            }
            return State::Done { pictures };
        }
        let before: Vec<bool> = ask.iter().map(|(s, r)| crate::meta::has_cached_shot(data_dir, s, r)).collect();
        let at = offset;
        let r = sc::run_until(&mut client, data_dir, &ask, &[Face::Snap], &|p| progress(State::Working { done: at + p.done, total, pictures: pictures + p.pictures }), stop);
        export_meta_snippets(data_dir, &ask);
        pictures += r.pictures;
        for ((s, rom), was) in ask.iter().zip(&before) {
            if !was && finalize_shot(data_dir, Face::Snap, s, rom) {
                got(Face::Snap, s, rom);
                misses.remove(&auth, Face::Snap, s, rom);
                misses_dirty = true;
            }
        }
        if r.ended != sc::Ended::Done {
            if misses_dirty {
                misses.save(data_dir, now_secs());
            }
            return match r.ended {
                sc::Ended::Stopped => State::Stopped { pictures },
                sc::Ended::Refused(why) => State::Refused(why.message()),
                sc::Ended::Done => unreachable!(),
            };
        }
        // Fallback to title screen (`sstitle`) only for matched games (those with ScreenScraper facts) that had no `ss`.
        let title_fallback: Vec<(String, PathBuf)> = ask
            .iter()
            .filter(|(s, rom)| !crate::meta::has_cached_shot(data_dir, s, rom) && pocket_ui::screenscraper_facts::load(data_dir, s, rom).is_some())
            .cloned()
            .collect();
        let mut ended = sc::Ended::Done;
        if !title_fallback.is_empty() {
            let r2 = sc::run_until(&mut client, data_dir, &title_fallback, &[Face::Title], &|p| progress(State::Working { done: at + games.len(), total, pictures: pictures + p.pictures }), stop);
            pictures += r2.pictures;
            for (s, rom) in &title_fallback {
                if finalize_shot(data_dir, Face::Title, s, rom) {
                    got(Face::Title, s, rom);
                    misses.remove(&auth, Face::Snap, s, rom);
                    misses_dirty = true;
                }
            }
            ended = r2.ended;
        }
        let now = now_secs();
        if ended == sc::Ended::Done {
            for (s, rom) in games {
                if !crate::meta::has_cached_shot(data_dir, s, rom) {
                    misses.record(&auth, Face::Snap, s, rom, now);
                    misses_dirty = true;
                }
            }
        }
        if misses_dirty {
            misses.save(data_dir, now);
        }
        match ended {
            sc::Ended::Done => {}
            sc::Ended::Stopped => return State::Stopped { pictures },
            sc::Ended::Refused(why) => return State::Refused(why.message()),
        }
    }
    State::Done { pictures }
}

/// Fetches the logos of `keys` that are not on the card, taking each off the list that was asked for or never can be. The
/// rest stays while nothing has said the day's limit yet: a game's answer does (a guest has no account to ask), then this is
/// worth another call. The first connection that fails ends it for this run. `came` is called for every logo saved;
/// their number, or what ScreenScraper refused.
fn fetch_logos(client: &mut sc::Client, data_dir: &Path, keys: &mut VecDeque<String>, came: &dyn Fn(&str), stop: &(dyn Fn() -> bool + Sync)) -> Result<usize, sc::Refusal> {
    use sc::SystemSpineFetch as Got;
    let mut saved = 0;
    while let Some(key) = keys.front().filter(|_| !stop()) {
        match client.download_system_spine(data_dir, key, pocket_ui::media::system_spine::Limits::Mini, stop)? {
            Got::LimitUnknown => break,
            Got::Skipped if stop() => break,
            Got::Unreachable => {
                keys.clear();
                break;
            }
            Got::Saved => {
                saved += 1;
                came(key);
            }
            Got::Present | Got::Missing | Got::Unsupported | Got::Skipped => {}
        }
        keys.pop_front();
    }
    Ok(saved)
}

/// ScreenScraper as the shelf runs it: as `boxart::BoxArt`, one run at a time on its own thread.
pub struct Scraper {
    state: Arc<Mutex<State>>,
    got: Arc<Mutex<Vec<(Face, String, PathBuf)>>>,
    /// The consoles whose logo came (`library::logo_key`).
    logos: Arc<Mutex<Vec<String>>>,
    fresh: Arc<AtomicBool>,
    busy: Arc<AtomicBool>,
    /// The running run's own stop (a fresh one per run: a stop never reaches the next run).
    stop: Arc<AtomicBool>,
    pub pause: Arc<AtomicBool>,
    next: Option<std::time::Instant>,
    /// Runs started (the tests count them).
    pub runs: usize,
}

impl Default for Scraper {
    fn default() -> Self {
        Scraper {
            state: Arc::new(Mutex::new(State::Idle)),
            got: Default::default(),
            logos: Default::default(),
            fresh: Default::default(),
            busy: Default::default(),
            stop: Default::default(),
            pause: Default::default(),
            next: None,
            runs: 0,
        }
    }
}

/// pocket-ui's ScreenScraper id is in this build (the release build's; a build without it has no ScreenScraper at all).
pub fn available() -> bool {
    sc::available() || std::env::var_os("POCKET_MINI_SCREENSCRAPER_REPLAY").is_some()
}

fn dev() -> Option<sc::Dev> {
    sc::dev().or_else(|| std::env::var_os("POCKET_MINI_SCREENSCRAPER_REPLAY").map(|_| sc::Dev { id: "replay".into(), password: "replay".into(), softname: "pocket-ui-mini".into() }))
}

impl Scraper {
    pub fn state(&self) -> State {
        self.state.lock().unwrap().clone()
    }

    pub fn busy(&self) -> bool {
        self.busy.load(Relaxed)
    }

    pub fn admitted(&mut self) -> bool {
        !self.busy() && crate::memory::admit_download(&mut self.next)
    }

    /// Next time `tick` should check Wi-Fi or retry (`None` when disabled, running, or done for this run).
    pub fn next_due(&self, on: bool) -> Option<std::time::Instant> {
        if !on || self.busy() {
            return None;
        }
        let now = std::time::Instant::now();
        self.next.filter(|&t| t <= now + std::time::Duration::from_secs(3600))
    }

    pub fn take_fresh(&self) -> bool {
        self.fresh.swap(false, Relaxed)
    }

    /// The pictures saved since the last call.
    pub fn take_got(&self) -> Vec<(Face, String, PathBuf)> {
        std::mem::take(&mut *self.got.lock().unwrap())
    }

    /// The consoles whose logo was saved since the last call.
    pub fn take_logos(&self) -> Vec<String> {
        std::mem::take(&mut *self.logos.lock().unwrap())
    }

    pub fn stop(&self) {
        self.stop.store(true, Relaxed);
    }

    /// Switched on again: looked at at the next tick.
    pub fn wake(&mut self) {
        self.next = None;
        if !self.busy() {
            *self.state.lock().unwrap() = State::Idle;
            self.fresh.store(true, Relaxed);
        }
    }

    /// As `BoxArt::tick`: nothing while switched off; when it is time a sysfs look at Wi-Fi, and with Wi-Fi up and
    /// games in `todo()` a run on its own thread. `use_imgs` as there.
    pub fn tick(&mut self, on: bool, use_imgs: bool, data: &Path, wifi_up: &dyn Fn() -> bool, mut batches: crate::downloads::Batches, net: impl FnOnce() -> Box<dyn Net>) {
        let now = std::time::Instant::now();
        if !on || self.busy() || self.next.is_some_and(|t| now < t) {
            return;
        }
        let Some(dev) = dev() else { return };
        if self.next.is_none() {
            match self.state() {
                // A day's end or no answer: an hour before the next look (the day's file says when the day is over).
                State::Refused(_) => {
                    self.next = Some(now + std::time::Duration::from_secs(3600));
                    return;
                }
                State::Done { .. } => {
                    self.next = Some(now + std::time::Duration::from_secs(365 * 86_400));
                    return;
                }
                _ => {}
            }
        }
        self.next = Some(now + std::time::Duration::from_secs(30));
        if !wifi_up() {
            if self.state() != State::NoWifi {
                *self.state.lock().unwrap() = State::NoWifi;
                self.fresh.store(true, Relaxed);
            }
            return;
        }
        self.runs += 1;
        self.next = None;
        self.stop = Arc::new(AtomicBool::new(false));
        let (state, got, fresh, busy, stop, pause, data) = (self.state.clone(), self.got.clone(), self.fresh.clone(), self.busy.clone(), self.stop.clone(), self.pause.clone(), data.to_path_buf());
        let logos = self.logos.clone();
        // By the names the consoles are shown under now; one shown under another name wakes the scraper again.
        let mut consoles = crate::library::logo_keys(&batches.catalog);
        let net = net();
        busy.store(true, Relaxed);
        *state.lock().unwrap() = State::Working {
            done: 0,
            total: 0,
            pictures: 0,
        };
        fresh.store(true, Relaxed);
        let started = std::thread::Builder::new().name("screenscraper".into()).stack_size(512 * 1024).spawn(move || {
            crate::updui::lowest_priority();
            let halt = || {
                while pause.load(Relaxed) && !stop.load(Relaxed) {
                    std::thread::sleep(std::time::Duration::from_millis(200));
                }
                stop.load(Relaxed)
            };
            let mut imgs = crate::library::ImgIndex::default();
            let mut pictures = 0;
            // Before the games, whether or not one of them needs a picture, and again after answers about games while
            // some wait for the day's limit.
            let mut ask_logos = true;
            let end = loop {
                if halt() {
                    break State::Stopped { pictures };
                }
                if std::mem::take(&mut ask_logos) && !consoles.is_empty() {
                    let clock = sc::RealClock::new();
                    let Some(mut client) = sc::Client::new(net.as_ref(), &clock, sc::API, dev.clone(), account(&data)) else {
                        break State::Refused(sc::Refusal::Unreachable.message());
                    };
                    let came = |key: &str| {
                        logos.lock().unwrap().push(key.to_string());
                        fresh.store(true, Relaxed);
                    };
                    match fetch_logos(&mut client, &data, &mut consoles, &came, &halt) {
                        Ok(n) => pictures += n,
                        Err(why) => break State::Refused(why.message()),
                    }
                    if halt() {
                        break State::Stopped { pictures };
                    }
                }
                let Some(batch) = batches.next() else {
                    break State::Done { pictures };
                };
                let checked: Vec<_> = batch
                    .into_iter()
                    .map(|(s, p)| {
                        let spine = imgs.spine_path(&s, &p, &data).is_some();
                        let cover = imgs.cover_path_with(&s, &p, &data, use_imgs).is_some();
                        (s, p, spine, cover)
                    })
                    .collect();
                let games = todo(&data, &checked);
                if games.is_empty() {
                    continue;
                }
                let result = run(
                    net.as_ref(),
                    sc::API,
                    dev.clone(),
                    account(&data),
                    &data,
                    &games,
                    &|face, sys, rom| got.lock().unwrap().push((face, sys.to_string(), rom.to_path_buf())),
                    &|s| {
                        *state.lock().unwrap() = s;
                        fresh.store(true, Relaxed);
                    },
                    &halt,
                );
                match result {
                    State::Done { pictures: n } => {
                        pictures += n;
                        ask_logos = true;
                    }
                    other => break other,
                }
            };
            crate::log(&format!("ScreenScraper: {end:?}"));
            drop(net);
            drop(batches);
            crate::trim_heap();
            *state.lock().unwrap() = end;
            busy.store(false, Relaxed);
            fresh.store(true, Relaxed);
        });
        if started.is_err() {
            self.busy.store(false, Relaxed);
        }
    }

    /// The ScreenScraper row's value in Settings.
    pub fn value(&self, on: bool, data_dir: &Path) -> String {
        use crate::words::t;
        if !on {
            return t("Off");
        }
        match self.state() {
            State::Working { done, total, .. } => format!("{done} / {total}"),
            State::NoWifi => t("Waits for Wi-Fi"),
            _ => match account(data_dir) {
                Some(l) => l.user.clone(),
                None => t("Guest"),
            },
        }
    }

    /// The line under the row.
    pub fn about(&self, on: bool) -> String {
        use crate::words::t;
        if !on {
            return t("Spines and covers from ScreenScraper, when Wi-Fi is on");
        }
        match self.state() {
            State::Working { pictures, .. } => format!("{} · {pictures}", t("Getting spines from ScreenScraper")),
            State::Done { pictures } | State::Stopped { pictures } => format!("{} {pictures}", t("New spines and covers:")),
            State::Refused(why) => t(why),
            State::Idle | State::NoWifi => t("Your account: .pocket-mini/screenscraper.json"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mini-scraper-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    fn png(w: u32, h: u32) -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut e = png::Encoder::new(&mut out, w, h);
            e.set_color(png::ColorType::Rgb);
            e.write_header().unwrap().write_image_data(&vec![120; (w * h * 3) as usize]).unwrap();
        }
        out
    }

    /// ScreenScraper as a folder of answers, with every request counted.
    struct Counting(Replay, std::sync::atomic::AtomicUsize);

    impl Net for Counting {
        fn call(&self, m: &str, url: &str, t: Option<&str>, j: Option<&str>) -> Answer {
            self.1.fetch_add(1, Relaxed);
            self.0.call(m, url, t, j)
        }
        fn fetch(&self, url: &str, token: &str, part: &Path, size: u64, stop: &AtomicBool, p: &(dyn Fn(u64) + Sync)) -> Fetched {
            self.1.fetch_add(1, Relaxed);
            self.0.fetch(url, token, part, size, stop, p)
        }
    }

    fn answers(d: &Path) -> PathBuf {
        let a = d.join("answers");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::write(a.join("jeuInfos.json"), REPLAY_GAME).unwrap();
        std::fs::write(a.join("box-2D-side.png"), png(30, 300)).unwrap();
        std::fs::write(a.join("box-2D.png"), png(200, 280)).unwrap();
        a
    }

    /// A `jeuInfos` answer as the server gives it: the game, its pictures, and the guest's numbers for the day
    /// (without them no picture is asked for: the day's limit must be known first).
    const REPLAY_GAME: &[u8] = br#"{"response": {"ssuser": {"id": "", "maxthreads": "1", "maxdownloadspeed": "0", "maxrequestspermin": "6000", "maxrequestsperday": "20000", "maxrequestskoperday": "2000", "requeststoday": "0", "requestskotoday": "0"}, "jeu": {"id": "19512", "systeme": {"id": "12"}, "medias": [{"type": "box-2D-side", "region": "us", "format": "png"}, {"type": "box-2D", "region": "us", "format": "png"}]}}}"#;

    fn dev() -> sc::Dev {
        sc::Dev { id: "t".into(), password: "t".into(), softname: "pocket-ui-mini".into() }
    }

    /// A spine for every game without one, a cover only for the game without any: where the big pocket-ui keeps
    /// them, each one reported once; a second run asks for nothing.
    #[test]
    fn spines_and_missing_covers_come_into_pocket_ui_s_folders() {
        let d = dir("run");
        let data = d.join("data");
        let roms = d.join("Roms/GBA");
        std::fs::create_dir_all(&roms).unwrap();
        let (a, b) = (roms.join("Advance Wars (USA).gba"), roms.join("Golden Sun (USA).gba"));
        std::fs::write(&a, b"one").unwrap();
        std::fs::write(&b, b"two").unwrap();
        let games = vec![("gba".to_string(), a.clone(), false, true), ("gba".to_string(), b.clone(), false, false)];
        let t = todo(&data, &games);
        assert_eq!((t.spines.len(), t.covers.len()), (2, 1));
        let net = Counting(Replay(answers(&d)), Default::default());
        let saved = Mutex::new(Vec::new());
        let end = run(&net, sc::API, dev(), None, &data, &t, &|f, _, r| saved.lock().unwrap().push((f, r.to_path_buf())), &|_| {}, &|| false);
        assert_eq!(end, State::Done { pictures: 3 });
        for (face, rom) in [(Face::BoxSide, &a), (Face::BoxSide, &b), (Face::Cover, &b)] {
            assert!(pocket_ui::image::png_size(&sc::path(&data, face, "gba", rom)).is_some(), "{face:?} {rom:?}");
            assert!(saved.lock().unwrap().contains(&(face, rom.clone())));
        }
        assert!(!sc::path(&data, Face::Cover, "gba", &a).exists(), "a game with a cover gets none");
        let asked = net.1.load(Relaxed);
        let again = todo(&data, &games);
        assert!(again.is_empty(), "nothing left: {again:?}");
        assert_eq!(net.1.load(Relaxed), asked);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// As the libretro run: a game whose only cover is its `Imgs/` picture gets ScreenScraper's once those are passed
    /// over (Settings > pocket-ui covers only), and its own spine photo in `spines/` still counts as one.
    #[test]
    fn with_own_box_art_on_a_game_with_only_an_imgs_picture_gets_screenscraper_s_cover() {
        let _env = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = dir("own");
        let (data, rom) = (d.join("data"), d.join("Roms/GBA/Advance Wars (USA).gba"));
        for f in ["Imgs", "spines"] {
            std::fs::create_dir_all(d.join("Roms/GBA").join(f)).unwrap();
            std::fs::write(d.join(format!("Roms/GBA/{f}/Advance Wars (USA).png")), png(20, 20)).unwrap();
        }
        std::fs::write(&rom, b"one").unwrap();
        let answers = answers(&d);
        std::env::set_var("POCKET_MINI_SCREENSCRAPER_REPLAY", &answers);
        let mut s = Scraper::default();
        for (use_imgs, want) in [(true, false), (false, true)] {
            s.wake();
            s.tick(true, use_imgs, &data, &|| true, crate::downloads::Batches::fake(vec![("gba".into(), rom.clone())]), || -> Box<dyn Net> { Box::new(Replay(answers.clone())) });
            let t = std::time::Instant::now();
            while s.busy() {
                assert!(t.elapsed() < std::time::Duration::from_secs(10), "the run ends");
                std::thread::sleep(std::time::Duration::from_millis(5));
            }
            assert_eq!(sc::path(&data, Face::Cover, "gba", &rom).is_file(), want, "Imgs/ shown: {use_imgs}, {:?}", s.state());
            assert!(!sc::path(&data, Face::BoxSide, "gba", &rom).exists(), "the card's own spine photo stays the spine");
        }
        std::env::remove_var("POCKET_MINI_SCREENSCRAPER_REPLAY");
        assert_eq!(s.runs, 2);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Zero network: with Wi-Fi off, switched off, or a handheld without Wi-Fi, no run and no connection is made.
    #[test]
    fn with_wi_fi_off_or_switched_off_nothing_is_asked() {
        let d = dir("off");
        let mut s = Scraper::default();
        let t = || crate::downloads::Batches::fake(vec![("gba".into(), PathBuf::from("/card/Roms/GBA/A.gba"))]);
        s.tick(true, true, &d, &|| false, t(), || -> Box<dyn Net> { panic!("Wi-Fi off: no connection") });
        assert_eq!(s.runs, 0);
        s.next = None;
        s.tick(false, true, &d, &|| true, t(), || -> Box<dyn Net> { panic!("switched off: no connection") });
        assert_eq!(s.runs, 0);
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The account: the big pocket-ui's login file first, else the JSON written on a computer; a half one is none.
    #[test]
    fn the_account_comes_from_either_file() {
        let d = dir("account");
        assert!(account(&d).is_none());
        std::fs::write(d.join(ACCOUNT_FILE), r#"{"user": "robo", "password": ""}"#).unwrap();
        assert!(account(&d).is_none(), "no password: guest");
        std::fs::write(d.join(ACCOUNT_FILE), r#"{"user": " robo ", "password": "pw"}"#).unwrap();
        assert_eq!(account(&d).map(|l| l.user.clone()), Some("robo".to_string()));
        sc::save_login(&d, &sc::Login { user: "big".into(), password: "pw2".into() }).unwrap();
        assert_eq!(account(&d).map(|l| l.user.clone()), Some("big".to_string()));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// The answer folder the sims use maps each request to its file.
    #[test]
    fn replay_answers_by_request() {
        let d = dir("replay");
        let r = Replay(answers(&d));
        assert_eq!(r.call("GET", "https://api.screenscraper.fr/api2/jeuInfos.php?devid=x&crc=1", None, None).status, 200);
        let part = d.join("x.part");
        assert_eq!(r.fetch("https://api.screenscraper.fr/api2/mediaJeu.php?devid=x&media=box-2D-side%28us%29&x=1", "", &part, 0, &AtomicBool::new(false), &|_| {}), Fetched::Done);
        assert!(pocket_ui::image::png_size(&part).is_some());
        assert_eq!(r.call("GET", "https://api.screenscraper.fr/api2/ssuserInfos.php", None, None).status, 404);
        // A game's own answer and picture before the folder's.
        std::fs::create_dir_all(d.join("answers/games")).unwrap();
        std::fs::write(d.join("answers/games/Golden Sun (USA).gba.json"), b"own").unwrap();
        std::fs::create_dir_all(d.join("answers/box-2D-side")).unwrap();
        std::fs::write(d.join("answers/box-2D-side/77.png"), png(5, 50)).unwrap();
        assert_eq!(r.call("GET", "https://x/jeuInfos.php?devid=x&romnom=Golden%20Sun%20%28USA%29.gba&crc=1", None, None).body, b"own");
        assert_eq!(r.fetch("https://x/mediaJeu.php?jeuid=77&media=box-2D-side%28us%29", "", &part, 0, &AtomicBool::new(false), &|_| {}), Fetched::Done);
        assert_eq!(pocket_ui::image::png_size(&part), Some((5, 50)));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn misses_are_cached_and_skipped_until_expiry_login_or_rom_change() {
        let d = dir("miss-cache");
        let data = d.join("data");
        let roms = d.join("Roms/GBA");
        std::fs::create_dir_all(&roms).unwrap();
        let a = roms.join("Hack A.gba");
        let b = roms.join("Hack B.gba");
        std::fs::write(&a, b"rom-a-v1").unwrap();
        std::fs::write(&b, b"rom-b-v1").unwrap();
        let games = vec![("gba".to_string(), a.clone(), false, false), ("gba".to_string(), b.clone(), false, false)];

        // Empty replay folder returns 404 for every game (0 pictures).
        let empty = d.join("empty-answers");
        std::fs::create_dir_all(&empty).unwrap();
        let net = Counting(Replay(empty), Default::default());
        let first = todo(&data, &games);
        assert_eq!((first.spines.len(), first.covers.len()), (2, 2));
        let end = run(&net, sc::API, dev(), None, &data, &first, &|_, _, _| {}, &|_| {}, &|| false);
        assert_eq!(end, State::Done { pictures: 0 });
        assert!(data.join(MISS_FILE).is_file(), "miss cache must be written on Done with 0 pictures");
        let asked_first = net.1.load(Relaxed);
        assert!(asked_first > 0);

        // Immediately after: cached misses make todo empty (zero network work on the next launch).
        let now = now_secs();
        assert!(todo_at(&data, &games, now + 60).is_empty(), "cached misses must be skipped");

        // After 24h TTL: misses expire and games become eligible again.
        let expired = todo_at(&data, &games, now + MISS_TTL_SECS + 1);
        assert_eq!((expired.spines.len(), expired.covers.len()), (2, 2));

        // Adding a ScreenScraper account invalidates guest misses immediately.
        std::fs::write(data.join(ACCOUNT_FILE), r#"{"user":"player","password":"pw"}"#).unwrap();
        let signed_in = todo_at(&data, &games, now + 60);
        assert_eq!((signed_in.spines.len(), signed_in.covers.len()), (2, 2));
        std::fs::remove_file(data.join(ACCOUNT_FILE)).unwrap();

        // Replacing ROM A (different file size) or adding ROM C retries those without retrying unchanged ROM B.
        std::fs::write(&a, b"rom-a-updated-length").unwrap();
        let c = roms.join("New Game C.gba");
        std::fs::write(&c, b"rom-c").unwrap();
        let mut games2 = games.clone();
        games2.push(("gba".to_string(), c.clone(), false, false));
        let next = todo_at(&data, &games2, now + 60);
        assert_eq!(next.spines.len(), 2, "changed ROM A and new ROM C are retried, unchanged B stays cached");
        assert!(next.spines.iter().any(|(_, p)| p == &a));
        assert!(next.spines.iter().any(|(_, p)| p == &c));
        assert!(!next.spines.iter().any(|(_, p)| p == &b));

        // Stopped runs must never poison the miss cache.
        clear_misses(&data);
        let stopped_todo = todo(&data, &games);
        let end = run(&net, sc::API, dev(), None, &data, &stopped_todo, &|_, _, _| {}, &|_| {}, &|| true);
        assert_eq!(end, State::Stopped { pictures: 0 });
        assert_eq!(todo(&data, &games).spines.len(), 2, "stopped run must not cache unchecked games as misses");

        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn scraper_exports_meta_txt_and_scales_back_screenshot_to_320x240() {
        let d = dir("meta-shot");
        let data = d.join("data");
        let roms = d.join("Roms/SNES");
        std::fs::create_dir_all(&roms).unwrap();
        let rom = roms.join("Chrono Trigger (USA).sfc");
        std::fs::write(&rom, b"chrono-rom").unwrap();
        let a = d.join("answers");
        std::fs::create_dir_all(&a).unwrap();
        std::fs::write(
            a.join("jeuInfos.json"),
            br#"{"response":{"ssuser":{"id":"","maxthreads":"1","maxdownloadspeed":"0","maxrequestspermin":"6000","maxrequestsperday":"20000","maxrequestskoperday":"2000","requeststoday":"0","requestskotoday":"0"},"jeu":{"id":"42","systeme":{"id":"4"},"synopsis":[{"langue":"en","text":"Travel through time to stop Lavos."}],"genres":[{"principale":"1","noms":[{"langue":"en","text":"RPG"}]}],"developpeur":{"text":"Square"},"editeur":{"text":"Square"},"joueurs":{"text":"1"},"dates":[{"region":"us","text":"1995-08-11"}],"medias":[{"type":"box-2D-side","region":"us","format":"png"},{"type":"ss","region":"us","format":"png"}]}}}"#,
        )
        .unwrap();
        std::fs::write(a.join("box-2D-side.png"), png(30, 300)).unwrap();
        std::fs::write(a.join("ss.png"), png(640, 480)).unwrap();

        let games = vec![("snes".to_string(), rom.clone(), false, true)];
        let t = todo(&data, &games);
        assert_eq!((t.spines.len(), t.covers.len(), t.shots.len()), (1, 0, 1));
        let net = Counting(Replay(a), Default::default());
        let end = run(&net, sc::API, dev(), None, &data, &t, &|_, _, _| {}, &|_| {}, &|| false);
        assert_eq!(end, State::Done { pictures: 2 });
        assert!(crate::meta::meta_path(&data, "snes", &rom).is_file(), "compact meta txt exported");
        let shot = crate::meta::shot_path(&data, "snes", &rom);
        assert_eq!(pocket_ui::image::png_size(&shot), Some((320, 240)), "shot scaled to <= 320x240");
        assert!(!sc::path(&data, Face::Snap, "snes", &rom).exists(), "raw snap removed after scaling");
        assert!(todo(&data, &games).is_empty(), "second run asks nothing");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Captures every requested URL while replaying answers from disk.
    struct Recording(Replay, Mutex<Vec<String>>);

    impl Net for Recording {
        fn call(&self, m: &str, url: &str, t: Option<&str>, j: Option<&str>) -> Answer {
            self.1.lock().unwrap().push(url.to_string());
            self.0.call(m, url, t, j)
        }
        fn fetch(&self, url: &str, token: &str, part: &Path, size: u64, stop: &AtomicBool, p: &(dyn Fn(u64) + Sync)) -> Fetched {
            self.1.lock().unwrap().push(url.to_string());
            self.0.fetch(url, token, part, size, stop, p)
        }
    }

    #[test]
    fn box_2d_back_uses_zero_extra_jeu_infos_prioritizes_region_scales_and_caches_misses() {
        let d = dir("box-back");
        let data = d.join("data");
        let roms = d.join("Roms/SNES");
        std::fs::create_dir_all(&roms).unwrap();
        let with_back = roms.join("Chrono Trigger (Europe).sfc");
        let without_back = roms.join("No Back (USA).sfc");
        std::fs::write(&with_back, b"chrono-eu-rom").unwrap();
        std::fs::write(&without_back, b"noback-us-rom").unwrap();

        let a = d.join("answers");
        std::fs::create_dir_all(a.join("games")).unwrap();
        std::fs::write(
            a.join("games/Chrono Trigger (Europe).sfc.json"),
            br#"{"response":{"ssuser":{"id":"","maxthreads":"1","maxdownloadspeed":"0","maxrequestspermin":"6000","maxrequestsperday":"20000","maxrequestskoperday":"2000","requeststoday":"0","requestskotoday":"0"},"jeu":{"id":"42","systeme":{"id":"4"},"medias":[{"type":"box-2D-side","region":"eu","format":"png"},{"type":"box-2D-back","region":"jp","format":"png"},{"type":"box-2D-back","region":"eu","format":"png"},{"type":"ss","region":"eu","format":"png"}]}}}"#,
        )
        .unwrap();
        std::fs::write(
            a.join("games/No Back (USA).sfc.json"),
            br#"{"response":{"ssuser":{"id":"","maxthreads":"1","maxdownloadspeed":"0","maxrequestspermin":"6000","maxrequestsperday":"20000","maxrequestskoperday":"2000","requeststoday":"0","requestskotoday":"0"},"jeu":{"id":"43","systeme":{"id":"4"},"medias":[{"type":"box-2D-side","region":"us","format":"png"},{"type":"ss","region":"us","format":"png"}]}}}"#,
        )
        .unwrap();
        std::fs::write(a.join("box-2D-side.png"), png(30, 300)).unwrap();
        std::fs::write(a.join("box-2D-back.png"), png(800, 1200)).unwrap();
        std::fs::write(a.join("ss.png"), png(640, 480)).unwrap();

        let games = vec![
            ("snes".to_string(), with_back.clone(), false, true),
            ("snes".to_string(), without_back.clone(), false, true),
        ];
        let t = todo(&data, &games);
        assert_eq!((t.spines.len(), t.covers.len(), t.backs.len(), t.shots.len()), (2, 0, 2, 2));

        let net = Recording(Replay(a), Mutex::new(Vec::new()));
        let saved = Mutex::new(Vec::new());
        let end = run(&net, sc::API, dev(), None, &data, &t, &|f, _, r| saved.lock().unwrap().push((f, r.to_path_buf())), &|_| {}, &|| false);
        assert_eq!(end, State::Done { pictures: 5 });

        // Exactly 1 jeuInfos request per game across spines + backs + shots (0 extra jeuInfos for box-2D-back!).
        let urls = net.1.lock().unwrap().clone();
        let jeu_infos: Vec<&String> = urls.iter().filter(|u| u.contains("jeuInfos.php")).collect();
        assert_eq!(jeu_infos.len(), 2, "must not send extra jeuInfos for box-2D-back: {jeu_infos:?}");

        // Region prioritization: Europe ROM fetches box-2D-back(eu), not jp.
        let back_reqs: Vec<&String> = urls.iter().filter(|u| u.contains("box-2D-back")).collect();
        assert_eq!(back_reqs.len(), 1, "only game with box-2D-back is fetched: {back_reqs:?}");
        assert!(back_reqs[0].contains("box-2D-back%28eu%29") || back_reqs[0].contains("box-2D-back(eu)"), "expected eu region: {}", back_reqs[0]);

        // Scaled <= 400 x 520 into <data>/backs/snes/ and raw file in boxbacks/ removed immediately.
        let dst = crate::meta::back_path(&data, "snes", &with_back);
        assert_eq!(pocket_ui::image::png_size(&dst), Some((346, 520)));
        assert!(!sc::path(&data, Face::BoxBack, "snes", &with_back).exists(), "raw box-2D-back must be deleted immediately");
        assert!(saved.lock().unwrap().contains(&(Face::BoxBack, with_back.clone())));

        // Second game had no box-2D-back -> cached in 24h miss cache so next run asks for nothing.
        let now = now_secs();
        assert!(todo_at(&data, &games, now + 60).is_empty(), "missing box-2D-back must be cached in miss cache");
        let after_ttl = todo_at(&data, &games, now + MISS_TTL_SECS + 1);
        assert_eq!(after_ttl.backs, vec![("snes".to_string(), without_back.clone())]);
        assert!(after_ttl.spines.is_empty() && after_ttl.shots.is_empty());

        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Waits for the run on its thread.
    fn ended(s: &Scraper) {
        let t = std::time::Instant::now();
        while s.busy() {
            assert!(t.elapsed() < std::time::Duration::from_secs(20), "the run ends");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// The consoles' logos are looked for although no game lacks a picture, each by its own system id, kind and region;
    /// what came is reported by the console's name and never as a game's picture. A guest's logos wait until an answer
    /// about a game has said the day's limit.
    #[test]
    fn the_consoles_logos_come_without_a_game_in_need_of_a_picture() {
        let _env = crate::ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let d = dir("logos");
        let (data, answers) = (d.join("data"), answers(&d));
        let logo = |w: u32| {
            let mut out = Vec::new();
            let mut e = png::Encoder::new(&mut out, w, 20);
            e.set_color(png::ColorType::Rgba);
            let px: Vec<u8> = (0..w * 20).flat_map(|i| [0, 0, 0, if i % 3 == 0 { 0 } else { 255 }]).collect();
            e.write_header().unwrap().write_image_data(&px).unwrap();
            out
        };
        // The Game Boy Advance (12) has a one-colour logo for the US only; the Game Boy (9) only the coloured one.
        for (file, w) in [("systems/12/logo-monochrome(us).png", 61), ("systems/12/wheel(wor).png", 62), ("systems/9/wheel(eu).png", 63)] {
            std::fs::create_dir_all(answers.join(file).parent().unwrap()).unwrap();
            std::fs::write(answers.join(file), logo(w)).unwrap();
        }
        let games = [("gba", d.join("Roms/GBA/Advance Wars (USA).gba")), ("gb", d.join("Roms/GB/Tetris (World).gb"))];
        for (sys, rom) in &games {
            let stem = rom.with_extension("png");
            for f in [rom.clone(), rom.with_file_name("Imgs").join(stem.file_name().unwrap()), rom.with_file_name("spines").join(stem.file_name().unwrap()), crate::meta::back_path(&data, sys, rom), crate::meta::shot_path(&data, sys, rom)] {
                std::fs::create_dir_all(f.parent().unwrap()).unwrap();
                std::fs::write(f, png(20, 20)).unwrap();
            }
        }
        std::env::set_var("POCKET_MINI_SCREENSCRAPER_REPLAY", &answers);
        let list: Vec<_> = games.iter().map(|(s, p)| (s.to_string(), p.clone())).collect();
        assert!(todo(&data, &list.iter().map(|(s, p)| (s.clone(), p.clone(), true, true)).collect::<Vec<_>>()).is_empty(), "no game needs a picture");
        let mut s = Scraper::default();
        let run = |s: &mut Scraper, list: &[(String, PathBuf)]| {
            s.wake();
            s.tick(true, true, &data, &|| true, crate::downloads::Batches::fake(list.to_vec()), || -> Box<dyn Net> { Box::new(Replay(answers.clone())) });
            ended(s);
        };
        let width = |key: &str| pocket_ui::media::system_spine::cached(&data, key, pocket_ui::media::system_spine::Limits::Mini).map(|l| l.pic.w);

        run(&mut s, &list);
        assert_eq!((s.state(), s.take_logos().len()), (State::Done { pictures: 0 }, 0), "a guest, and no answer has said the day's limit");
        // A game without a spine: its answer says it, and the logos come in the same run.
        std::fs::remove_file(d.join("Roms/GB/spines/Tetris (World).png")).unwrap();
        run(&mut s, &list);
        assert_eq!((width("gba"), width("gb")), (Some(61), Some(63)));
        assert_eq!(s.take_logos(), ["gba", "gb"]);
        assert_eq!(s.state(), State::Done { pictures: 3 });
        let faces: Vec<Face> = s.take_got().into_iter().map(|g| g.0).collect();
        assert_eq!(faces, [Face::BoxSide], "a logo is no game's picture");
        // From here on without a game in need: one deleted comes back, the other is not asked for again.
        std::fs::remove_file(pocket_ui::media::system_spine::cache_path(&data, "gba")).unwrap();
        run(&mut s, &list);
        assert_eq!((width("gba"), s.take_logos(), s.take_got().len()), (Some(61), vec!["gba".to_string()], 0));
        run(&mut s, &list);
        assert!(s.take_logos().is_empty());
        std::env::remove_var("POCKET_MINI_SCREENSCRAPER_REPLAY");
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A console's picture by its system id, kind and region; one the folder doesn't have is answered as the server does.
    #[test]
    fn replay_answers_for_a_console_by_id_kind_and_region() {
        let d = dir("replay-systems");
        std::fs::create_dir_all(d.join("systems/1")).unwrap();
        std::fs::write(d.join("systems/1/logo-monochrome(us).png"), png(30, 10)).unwrap();
        let (r, part) = (Replay(d.clone()), d.join("x.part"));
        let ask = |id: u32, media: &str| {
            let url = format!("https://x/mediaSysteme.php?devid=x&systemeid={id}&media={media}&outputformat=png");
            assert_eq!(r.fetch(&url, "", &part, 0, &AtomicBool::new(false), &|_| {}), Fetched::Done);
            std::fs::read(&part).unwrap()
        };
        assert!(ask(1, "logo-monochrome%28us%29") == png(30, 10));
        for (id, media) in [(1, "logo-monochrome%28wor%29"), (1, "wheel%28us%29"), (2, "logo-monochrome%28us%29")] {
            assert_eq!(ask(id, media), b"NOMEDIA", "{id} {media}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }
}
