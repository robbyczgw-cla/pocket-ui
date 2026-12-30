//! Box art for games that have none, from the libretro thumbnail collection (free, no account), as the big pocket-ui
//! fetches it (`pocket_ui::covers`: the same names, the same matching, the same `<data>/covers/<system>/<rom>.png` and
//! `.missing` lists), over HTTPS without curl (the Miyoo has none). The collection's own server
//! (thumbnails.libretro.com) first; when it lists nothing, its GitHub repositories (`libretro-thumbnails`). Both
//! listings are read as they stream in, never whole in memory (`index_names`, `tree_names`).
//!
//! Only while Wi-Fi is up (`net`): with Wi-Fi off or on a handheld without it nothing is started, asked or written.
//! One thread at the lowest priority, one system's names in memory at a time, paused while the insert scene runs; a
//! server that does not answer three times in a row ends the run (looked at again ten minutes later).

use std::io::Read;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Arc, Mutex};

const BASE: &str = "https://thumbnails.libretro.com";
const GITHUB_API: &str = "https://api.github.com/repos/libretro-thumbnails";
const GITHUB_RAW: &str = "https://raw.githubusercontent.com/libretro-thumbnails";
/// A system's listing on the collection's server (an HTML page of names; the biggest, arcade, is about 3 MB).
const MAX_LIST: u64 = 6 << 20;
/// One picture (the collection's are 512 px wide, 50-600 KB).
const MAX_PICTURE: u64 = 3 << 20;
/// Failed requests in a row after which a run ends (`pocket_ui::covers::GIVE_UP_AFTER`).
const GIVE_UP_AFTER: usize = pocket_ui::covers::GIVE_UP_AFTER;

#[derive(Clone, Debug, PartialEq)]
pub enum Status {
    /// Nothing looked at yet.
    Idle,
    /// Games without box art wait for Wi-Fi.
    NoWifi,
    Working { done: usize, total: usize, found: usize },
    /// The run ended: covers found, games the collection has none for.
    Done { found: usize, missing: usize },
    /// The server did not answer.
    Unreachable,
    /// Stopped before its end (box art switched off, a game started): `done` of the games looked at. Not an answer
    /// about the rest: the next run asks for them.
    Stopped { done: usize, found: usize },
}

/// What a request gave: the answer to read, "not there" (the server answered 404), or no answer.
pub enum Reply {
    Body(Box<dyn Read + Send>),
    NotThere,
    Failed,
}

/// The way to the collection: HTTPS in the app, a stand-in in the tests.
pub trait Remote: Send + Sync {
    fn open(&self, url: &str) -> Reply;

    /// The whole answer, at most `limit` bytes (None: not there, no answer or too big).
    fn get(&self, url: &str, limit: u64) -> Option<Vec<u8>> {
        let Reply::Body(r) = self.open(url) else { return None };
        let mut out = Vec::new();
        r.take(limit + 1).read_to_end(&mut out).ok()?;
        (out.len() as u64 <= limit).then_some(out)
    }
}

/// The collection over HTTPS, answers gzipped (`$POCKET_MINI_BOXART_URL` for a local test server instead of
/// libretro's).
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

impl Remote for Https {
    fn open(&self, url: &str) -> Reply {
        match self.agent.get(url).call() {
            Ok(r) => Reply::Body(Box::new(r.into_reader())),
            Err(ureq::Error::Status(404, _)) => Reply::NotThere,
            Err(e) => {
                crate::log(&format!("box art: {url}: {e}"));
                Reply::Failed
            }
        }
    }
}

fn base() -> String {
    std::env::var("POCKET_MINI_BOXART_URL").ok().filter(|u| !u.is_empty()).unwrap_or_else(|| BASE.to_string())
}

/// `s` as a URL path segment (libretro's names have spaces, brackets, commas, ampersands).
fn encode(s: &str) -> String {
    s.bytes()
        .map(|b| match b {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
            _ => format!("%{b:02X}"),
        })
        .collect()
}

/// A playlist's GitHub repository: spaces become `_`, what a repository name can't have is left out (as
/// `pocket_ui::covers` names it).
fn repository(playlist: &str) -> String {
    playlist
        .chars()
        .filter_map(|ch| match ch {
            'a'..='z' | 'A'..='Z' | '0'..='9' | '-' | '_' | '.' => Some(ch),
            ' ' => Some('_'),
            _ => None,
        })
        .collect()
}

/// What the matching (`pocket_ui::covers::pick`) could choose for a system's games on the card: a name that shares a
/// word of three letters or more with one of them, or starts with the same four letters ("Mega Man" for "Megaman").
/// Only these become the index: a system has up to 9,000 names, and all of them as an index took 8.6 MiB of heap
/// (NES), a quarter of what the whole shelf may use.
pub struct Wanted {
    words: std::collections::HashSet<String>,
    starts: std::collections::HashSet<String>,
}

/// The words of a name as the filter sees them: lowercase letters and digits, (…) and […] groups left out.
fn words_of(name: &str) -> Vec<String> {
    let mut out = Vec::new();
    let (mut word, mut depth) = (String::new(), 0);
    for ch in name.chars().chain(std::iter::once(' ')) {
        match ch {
            '(' | '[' => depth += 1,
            ')' | ']' => depth = (depth - 1).max(0),
            _ if depth == 0 && ch.is_alphanumeric() => word.extend(ch.to_lowercase()),
            _ => {}
        }
        if !(depth == 0 && ch.is_alphanumeric()) && !word.is_empty() {
            out.push(std::mem::take(&mut word));
        }
    }
    out
}

fn start_of(name: &str) -> String {
    pocket_ui::covers::normalize(name).chars().take(4).collect()
}

impl Wanted {
    pub fn new<'a>(stems: impl IntoIterator<Item = &'a str>) -> Wanted {
        let (mut words, mut starts) = (std::collections::HashSet::new(), std::collections::HashSet::new());
        for s in stems {
            words.extend(words_of(s).into_iter().filter(|w| w.chars().count() >= 3));
            starts.insert(start_of(s));
        }
        Wanted { words, starts }
    }

    pub fn wants(&self, name: &str) -> bool {
        self.starts.contains(&start_of(name)) || words_of(name).iter().any(|w| self.words.contains(w))
    }
}

/// The `.png` names of the collection server's listing page (HTML: `<a href="Advance%20Wars%20%28USA%29.png">`) that
/// `keep` wants, as `pocket_ui::covers::parse_index` reads the whole page, but read as the bytes come: only a chunk and
/// the name being read are held, never the page. `None`: the answer broke off or passed `limit` bytes; else the names
/// kept and whether the page listed any picture at all (a page with none: the server has nothing, GitHub is asked).
pub fn index_names(mut r: impl Read, limit: u64, keep: &dyn Fn(&str) -> bool) -> Option<(Vec<String>, bool)> {
    const KEY: &[u8] = b"href=\"";
    let (mut names, mut listed) = (Vec::new(), false);
    let mut take = |href: &[u8]| {
        let href = String::from_utf8_lossy(href);
        if href.ends_with(".png") {
            listed = true;
            // The library's own reading of one link: the same decoding as for the whole page.
            for name in pocket_ui::covers::parse_index(&format!("href=\"{href}\"")) {
                if keep(&name) {
                    names.push(name);
                }
            }
        }
    };
    let mut chunk = vec![0u8; 32 * 1024];
    // What is not read through yet: at most a link and a chunk.
    let mut pending: Vec<u8> = Vec::new();
    let mut total = 0u64;
    loop {
        let n = r.read(&mut chunk).ok()?;
        total += n as u64;
        if total > limit {
            return None;
        }
        let ended = n == 0;
        pending.extend_from_slice(&chunk[..n]);
        let mut at = 0;
        loop {
            let Some(k) = pending[at..].windows(KEY.len()).position(|w| w == KEY) else {
                // Keep what may be the start of the next key.
                at = pending.len().saturating_sub(KEY.len() - 1).max(at);
                break;
            };
            let start = at + k + KEY.len();
            match pending[start..].iter().position(|&b| b == b'"') {
                Some(e) => {
                    take(&pending[start..start + e]);
                    at = start + e + 1;
                }
                None if ended => {
                    // The page ends inside a link: what is there, as the whole page's reading takes it.
                    take(&pending[start..]);
                    at = pending.len();
                    break;
                }
                None => {
                    at += k;
                    break;
                }
            }
        }
        pending.drain(..at.min(pending.len()));
        if ended {
            return Some((names, listed));
        }
    }
}

/// The `.png` names in a GitHub tree listing (`{"tree":[{"path":"A (USA).png",…},…]}`) that `keep` wants, read as the
/// bytes come: only a name at a time is held, never the listing (2 MB for the Game Boy Advance).
pub fn tree_names(mut r: impl Read, keep: &dyn Fn(&str) -> bool) -> Option<Vec<String>> {
    const KEY: &[u8] = b"\"path\"";
    let mut names = Vec::new();
    let mut chunk = vec![0u8; 32 * 1024];
    // The part of the listing not looked at yet (at most a name and a chunk).
    let mut pending: Vec<u8> = Vec::new();
    let mut ended = false;
    while !ended {
        let n = r.read(&mut chunk).ok()?;
        ended = n == 0;
        pending.extend_from_slice(&chunk[..n]);
        let mut at = 0;
        loop {
            let Some(k) = pending[at..].windows(KEY.len()).position(|w| w == KEY) else {
                // Keep a possible start of the key.
                at = pending.len().saturating_sub(KEY.len());
                break;
            };
            let mut i = at + k + KEY.len();
            while pending.get(i).is_some_and(|b| b.is_ascii_whitespace() || *b == b':') {
                i += 1;
            }
            if pending.get(i) != Some(&b'"') {
                if i >= pending.len() && !ended {
                    at += k;
                    break;
                }
                at = i;
                continue;
            }
            // The string, its escapes undone; incomplete: wait for more.
            let (mut s, mut j, mut done) = (Vec::new(), i + 1, false);
            while j < pending.len() {
                match pending[j] {
                    b'"' => {
                        done = true;
                        break;
                    }
                    b'\\' if j + 1 < pending.len() => {
                        match pending[j + 1] {
                            b'u' if j + 5 < pending.len() => {
                                let hex = std::str::from_utf8(&pending[j + 2..j + 6]).ok().and_then(|h| u32::from_str_radix(h, 16).ok());
                                if let Some(c) = hex.and_then(char::from_u32) {
                                    s.extend_from_slice(c.to_string().as_bytes());
                                }
                                j += 6;
                                continue;
                            }
                            b'u' => break,
                            b'n' => s.push(b'\n'),
                            b't' => s.push(b'\t'),
                            c => s.push(c),
                        }
                        j += 2;
                    }
                    b'\\' => break,
                    c => {
                        s.push(c);
                        j += 1;
                    }
                }
            }
            if !done {
                at += k;
                break;
            }
            if let Some(name) = String::from_utf8(s).ok().and_then(|p| p.strip_suffix(".png").map(str::to_string)) {
                if !name.contains('/') && keep(&name) {
                    names.push(name);
                }
            }
            at = j + 1;
        }
        pending.drain(..at.min(pending.len()));
    }
    Some(names)
}

/// A git symlink in the GitHub repository comes as its target's path, not as the picture (a sixth of the SNES box
/// art): the target's address in the same folder, or None for a picture or anything else.
fn link_target(url: &str, bytes: &[u8]) -> Option<String> {
    if bytes.len() > 512 || bytes.starts_with(b"\x89PNG") || !url.starts_with(GITHUB_RAW) {
        return None;
    }
    let target = std::str::from_utf8(bytes).ok()?.trim();
    if !target.ends_with(".png") || target.starts_with('/') || target.contains(['\n', '\\']) {
        return None;
    }
    let (dir, _) = url.rsplit_once('/')?;
    let mut parts: Vec<String> = dir.split('/').map(str::to_string).collect();
    for seg in target.split('/') {
        match seg {
            ".." => {
                parts.pop()?;
            }
            "." | "" => {}
            seg => parts.push(encode(seg)),
        }
    }
    let out = parts.join("/");
    out.starts_with(GITHUB_RAW).then_some(out)
}

/// The games of `games` (system, ROM, has a picture of the card's own) that may get box art: a system the collection
/// has, no picture yet, none saved yet, not on the system's `.missing` list.
pub fn todo(data: &Path, games: &[(String, PathBuf, bool)]) -> Vec<(String, PathBuf)> {
    let mut missing: std::collections::HashMap<&str, std::collections::HashSet<String>> = Default::default();
    games
        .iter()
        .filter(|(sys, rom, has_cover)| {
            if *has_cover || pocket_ui::covers::playlist(sys).is_none() || pocket_ui::covers::cover_path(data, sys, rom).exists() {
                return false;
            }
            let stem = rom.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
            !missing.entry(sys.as_str()).or_insert_with(|| pocket_ui::covers::listed_missing(data, sys)).contains(stem)
        })
        .map(|(s, r, _)| (s.clone(), r.clone()))
        .collect()
}

/// Where a system's names came from: the collection's server, its GitHub repository, or nowhere (no answer).
enum Names {
    Server(pocket_ui::covers::Index),
    GitHub(pocket_ui::covers::Index),
    None,
}

/// A system's names that `wanted` may match: the server's listing, else the GitHub repository's. Counts the requests
/// that got no answer.
fn names_of(remote: &dyn Remote, base: &str, list: &str, wanted: &Wanted, failures: &mut usize) -> Names {
    // Streamed (up to 3 MB for arcade, on a handheld with 128 MB): only the names this system's games may match stay.
    if let Reply::Body(r) = remote.open(&format!("{base}/{}/Named_Boxarts/", encode(list))) {
        if let Some((names, true)) = index_names(r, MAX_LIST, &|n| wanted.wants(n)) {
            *failures = 0;
            return Names::Server(pocket_ui::covers::Index::new(names));
        }
    }
    match remote.open(&format!("{GITHUB_API}/{}/git/trees/master:Named_Boxarts", repository(list))) {
        Reply::Body(r) => match tree_names(r, &|n| wanted.wants(n)) {
            Some(names) => {
                *failures = 0;
                Names::GitHub(pocket_ui::covers::Index::new(names))
            }
            None => {
                crate::log(&format!("box art: {list}: GitHub's listing broke off"));
                *failures += 1;
                Names::None
            }
        },
        Reply::NotThere => Names::None,
        Reply::Failed => {
            *failures += 1;
            Names::None
        }
    }
}

/// One run over `games` (grouped by system, as `todo` gives them). Calls `got` for each cover saved, `progress`
/// after each game; `stop` ends it after the game it is on, `pause` holds it.
#[cfg(test)]
pub fn fetch(
    remote: &dyn Remote,
    data: &Path,
    games: &[(String, PathBuf)],
    got: &dyn Fn(&str, &Path),
    progress: &dyn Fn(Status),
    stop: &dyn Fn() -> bool,
    pause: &dyn Fn() -> bool,
) -> Status {
    fetch_batch(remote, data, games, got, progress, stop, pause, &mut None, &[])
}

fn fetch_batch(
    remote: &dyn Remote,
    data: &Path,
    games: &[(String, PathBuf)],
    got: &dyn Fn(&str, &Path),
    progress: &dyn Fn(Status),
    stop: &dyn Fn() -> bool,
    pause: &dyn Fn() -> bool,
    names: &mut Option<(&'static str, Names)>,
    catalog: &[pocket_ui::library::System],
) -> Status {
    let base = base();
    let total = games.len();
    let (mut done, mut found, mut missing, mut failures) = (0, 0, 0, 0);

    for (sys, rom) in games {
        while pause() && !stop() {
            std::thread::sleep(std::time::Duration::from_millis(200));
        }
        if stop() {
            return Status::Stopped { done, found };
        }
        let Some(list) = pocket_ui::covers::playlist(sys) else { continue };
        if names.as_ref().is_none_or(|(l, _)| *l != list) {
            // One system's names at a time: the one before is dropped first.
            drop(names.take());
            // The names this system's games could match (the games come grouped by system).
            let wanted = if catalog.is_empty() {
                Wanted::new(
                    games
                        .iter()
                        .filter(|(s, _)| pocket_ui::covers::playlist(s) == Some(list))
                        .filter_map(|(_, r)| r.file_stem().and_then(|s| s.to_str())),
                )
            } else {
                Wanted::new(
                    catalog
                        .iter()
                        .filter(|s| pocket_ui::covers::playlist(&s.name) == Some(list))
                        .flat_map(|s| s.games.iter())
                        .filter_map(|g| g.path.file_stem()?.to_str()),
                )
            };
            *names = Some((list, names_of(remote, &base, list, &wanted, &mut failures)));
            if failures > 0 {
                // Neither the server nor GitHub listed anything (down, or GitHub's hourly limit): later.
                return Status::Unreachable;
            }
        }
        let (idx, url_of): (&pocket_ui::covers::Index, Box<dyn Fn(&str) -> String>) = match names.as_ref().map(|(_, n)| n) {
            Some(Names::Server(i)) => (i, Box::new(|name: &str| format!("{base}/{}/Named_Boxarts/{}.png", encode(list), encode(name)))),
            Some(Names::GitHub(i)) => (i, Box::new(|name: &str| format!("{GITHUB_RAW}/{}/master/Named_Boxarts/{}.png", repository(list), encode(name)))),
            _ => {
                done += 1;
                progress(Status::Working { done, total, found });
                continue;
            }
        };
        let stem = rom.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        let name = if pocket_ui::arcade_names::is_arcade(sys) { pocket_ui::covers::pick_arcade(stem, None, idx) } else { pocket_ui::covers::pick(stem, None, idx) };
        match name {
            Some(name) => {
                let url = url_of(name);
                let dest = pocket_ui::covers::cover_path(data, sys, rom);
                let saved = match save(remote, &url, &dest) {
                    Saved::Link(target) => save(remote, &target, &dest),
                    other => other,
                };
                match saved {
                    Saved::Picture => {
                        found += 1;
                        failures = 0;
                        got(sys, rom);
                    }
                    _ => failures += 1,
                }
            }
            None => {
                // The collection has nothing for it: noted, never asked again.
                missing += 1;
                let file = data.join("covers").join(sys).join(".missing");
                let mut text = std::fs::read_to_string(&file).unwrap_or_default();
                if !text.lines().any(|l| l == stem) {
                    text.push_str(stem);
                    text.push('\n');
                    let _ = std::fs::create_dir_all(data.join("covers").join(sys));
                    let _ = pocket_ui::fsutil::write_atomic(&file, text.as_bytes());
                }
            }
        }
        done += 1;
        progress(Status::Working { done, total, found });
        if failures >= GIVE_UP_AFTER {
            return Status::Unreachable;
        }
    }
    Status::Done { found, missing }
}

enum Saved {
    Picture,
    /// A git link: the picture is at this address.
    Link(String),
    Nothing,
}

/// The picture at `url` into `dest`, streamed through `<dest>.part` (never whole in memory), kept only when it is a
/// PNG of a sane size.
fn save(remote: &dyn Remote, url: &str, dest: &Path) -> Saved {
    let Reply::Body(r) = remote.open(url) else { return Saved::Nothing };
    if let Some(d) = dest.parent() {
        let _ = std::fs::create_dir_all(d);
    }
    let part = dest.with_extension("part");
    let copied = std::fs::File::create(&part).and_then(|mut f| {
        let n = std::io::copy(&mut r.take(MAX_PICTURE + 1), &mut f)?;
        f.sync_all()?;
        Ok(n)
    });
    let mut head = [0u8; 512];
    let n = match (copied, std::fs::File::open(&part)) {
        (Ok(n), Ok(mut f)) if n <= MAX_PICTURE => {
            let got = f.read(&mut head).unwrap_or(0);
            if n <= 512 { n as usize } else { got }
        }
        _ => 0,
    };
    if png_size(&head[..n]).is_some() && std::fs::rename(&part, dest).is_ok() {
        return Saved::Picture;
    }
    let _ = std::fs::remove_file(&part);
    link_target(url, &head[..n]).map_or(Saved::Nothing, Saved::Link)
}

/// A PNG's size from its header: what came is a picture, not an error page.
fn png_size(b: &[u8]) -> Option<(u32, u32)> {
    if b.len() < 24 || &b[..8] != b"\x89PNG\r\n\x1a\n" || &b[12..16] != b"IHDR" {
        return None;
    }
    let w = u32::from_be_bytes(b[16..20].try_into().ok()?);
    let h = u32::from_be_bytes(b[20..24].try_into().ok()?);
    (w > 0 && h > 0 && w <= 4096 && h <= 4096).then_some((w, h))
}

/// The automatic box art as the shelf runs it: started while Wi-Fi is up and games lack covers, at most one run at a
/// time, its saved covers handed to the shelf (`take_got`).
pub struct BoxArt {
    status: Arc<Mutex<Status>>,
    got: Arc<Mutex<Vec<(String, PathBuf)>>>,
    fresh: Arc<AtomicBool>,
    busy: Arc<AtomicBool>,
    /// The running run's own stop: every run gets a fresh one, so a stop (box art switched off, a game started that
    /// then did not start) ends that run only, never the ones after it.
    stop: Arc<AtomicBool>,
    pub pause: Arc<AtomicBool>,
    /// When to look at Wi-Fi again (a run that ended unreachable waits ten minutes).
    next: Option<std::time::Instant>,
    /// Runs started (the tests count them).
    pub runs: usize,
}

impl Default for BoxArt {
    fn default() -> Self {
        BoxArt {
            status: Arc::new(Mutex::new(Status::Idle)),
            got: Default::default(),
            fresh: Default::default(),
            busy: Default::default(),
            stop: Default::default(),
            pause: Default::default(),
            next: None,
            runs: 0,
        }
    }
}

impl BoxArt {
    pub fn status(&self) -> Status {
        self.status.lock().unwrap().clone()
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

    /// The covers saved since the last call.
    pub fn take_got(&self) -> Vec<(String, PathBuf)> {
        std::mem::take(&mut *self.got.lock().unwrap())
    }

    /// Ends the running run after the game it is on (box art switched off, a game starts). The next run is not
    /// touched: it gets a stop of its own.
    pub fn stop(&self) {
        self.stop.store(true, Relaxed);
    }

    /// Box art switched on again: looked at at the next tick, whatever the last run said.
    pub fn wake(&mut self) {
        self.next = None;
        if !self.busy() {
            *self.status.lock().unwrap() = Status::Idle;
            self.fresh.store(true, Relaxed);
        }
    }

    /// Called from the shell's loop now and then: when it is time, `wifi_up()` is asked (a sysfs read, nothing more)
    /// and, with Wi-Fi up and games in `todo()`, a run starts on its own thread. Nothing at all while it is switched off
    /// (`on` false: off in Settings, or a handheld without Wi-Fi). Without `use_imgs` (Settings > pocket-ui covers only) a game
    /// whose only picture is in `Imgs/` counts as one without a cover.
    pub fn tick(
        &mut self,
        on: bool,
        use_imgs: bool,
        data: &Path,
        wifi_up: &dyn Fn() -> bool,
        mut batches: crate::downloads::Batches,
        remote: impl FnOnce() -> Box<dyn Remote>,
    ) {
        let now = std::time::Instant::now();
        if !on || self.busy() || self.next.is_some_and(|t| now < t) {
            return;
        }
        if self.next.is_none() {
            match self.status() {
                Status::Unreachable => {
                    // The server did not answer: ten minutes before the next try.
                    self.next = Some(now + std::time::Duration::from_secs(600));
                    return;
                }
                Status::Done { .. } => {
                    // Every game was asked for once: what is left (a system the collection does not list, a picture
                    // that did not come) waits for the next start, not another run every 30 seconds.
                    self.next = Some(now + std::time::Duration::from_secs(365 * 86_400));
                    return;
                }
                _ => {}
            }
        }
        self.next = Some(now + std::time::Duration::from_secs(30));
        if !wifi_up() {
            if self.status() != Status::NoWifi {
                *self.status.lock().unwrap() = Status::NoWifi;
                self.fresh.store(true, Relaxed);
            }
            return;
        }
        self.runs += 1;
        // After the run: looked at again at once (an unreachable server waits, above; a finished run waits for the
        // next start, below).
        self.next = None;
        self.stop = Arc::new(AtomicBool::new(false));
        let (status, got, fresh, busy, stop, pause, data) = (self.status.clone(), self.got.clone(), self.fresh.clone(), self.busy.clone(), self.stop.clone(), self.pause.clone(), data.to_path_buf());
        let remote = remote();
        busy.store(true, Relaxed);
        *status.lock().unwrap() = Status::Working { done: 0, total: 0, found: 0 };
        fresh.store(true, Relaxed);
        let started = std::thread::Builder::new().name("box-art".into()).stack_size(512 * 1024).spawn(move || {
            crate::updui::lowest_priority();
            let mut imgs = crate::library::ImgIndex::default();
            let mut names = None;
            let (mut found, mut missing) = (0, 0);
            let end = loop {
                if stop.load(Relaxed) {
                    break Status::Stopped { done: found + missing, found };
                }
                let Some(batch) = batches.next() else {
                    break Status::Done { found, missing };
                };
                let checked: Vec<_> = batch
                    .into_iter()
                    .map(|(s, p)| {
                        let has = imgs.cover_path_with(&s, &p, &data, use_imgs).is_some();
                        (s, p, has)
                    })
                    .collect();
                let games = todo(&data, &checked);
                if games.is_empty() {
                    continue;
                }
                let result = fetch_batch(
                    remote.as_ref(),
                    &data,
                    &games,
                    &|sys, rom| got.lock().unwrap().push((sys.to_string(), rom.to_path_buf())),
                    &|s| {
                        *status.lock().unwrap() = s;
                        fresh.store(true, Relaxed);
                    },
                    &|| stop.load(Relaxed),
                    &|| pause.load(Relaxed),
                    &mut names,
                    &batches.catalog,
                );
                match result {
                    Status::Done { found: f, missing: m } => {
                        found += f;
                        missing += m;
                    }
                    other => break other,
                }
            };
            crate::log(&format!("box art: {end:?}"));
            drop(remote);
            drop(batches);
            crate::trim_heap();
            *status.lock().unwrap() = end;
            busy.store(false, Relaxed);
            fresh.store(true, Relaxed);
        });
        if started.is_err() {
            self.busy.store(false, Relaxed);
        }
    }

    /// The Box art row's value in Settings.
    pub fn value(&self, on: bool) -> String {
        use crate::words::t;
        if !on {
            return t("Off");
        }
        match self.status() {
            Status::Working { done, total, .. } => format!("{done} / {total}"),
            Status::NoWifi => t("Waits for Wi-Fi"),
            _ => t("On"),
        }
    }

    /// The line under the row; `use_imgs`: the card's `Imgs/` pictures are shown (Settings > pocket-ui covers only is off).
    pub fn about(&self, on: bool, use_imgs: bool) -> String {
        use crate::words::t;
        if !on {
            return if use_imgs { t("Your own pictures in Imgs/ always show") } else { t("Only covers in .pocket-mini/covers/ show") };
        }
        match self.status() {
            Status::Working { found, .. } => format!("{} · {found}", t("Getting covers from libretro")),
            Status::Done { found, missing } => format!("{} {found} · {} {missing}", t("New covers:"), t("none found:")),
            Status::Unreachable => t("The cover server didn't answer. It tries again later"),
            Status::Stopped { found, .. } => format!("{} {found}", t("New covers:")),
            Status::NoWifi => t("Covers for games without one, when Wi-Fi is on"),
            Status::Idle => t("Covers for games without one, when Wi-Fi is on"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::atomic::AtomicUsize;

    /// The collection in memory: its listings and pictures by URL, every request counted.
    struct Fake {
        pages: std::collections::HashMap<String, Vec<u8>>,
        asked: AtomicUsize,
        /// No answer at all (else: 404 for what it does not have).
        down: bool,
    }

    impl Remote for Fake {
        fn open(&self, url: &str) -> Reply {
            self.asked.fetch_add(1, Relaxed);
            match self.pages.get(url) {
                Some(b) => Reply::Body(Box::new(std::io::Cursor::new(b.clone()))),
                None if self.down => Reply::Failed,
                None => Reply::NotThere,
            }
        }
    }

    fn png() -> Vec<u8> {
        let mut out = Vec::new();
        {
            let mut e = png::Encoder::new(&mut out, 2, 3);
            e.set_color(png::ColorType::Rgb);
            e.write_header().unwrap().write_image_data(&[200; 18]).unwrap();
        }
        out
    }

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mini-boxart-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A server's listing page made as it is read, never whole: `n` links of the same length, the reader's position
    /// shared, so a test can see how far the reading ran ahead of a name.
    struct Page {
        n: usize,
        at: Arc<std::sync::atomic::AtomicU64>,
    }

    const LINK: usize = 70;

    fn link(i: usize) -> String {
        let l = format!("<a href=\"Game%20{i:07}%20%28USA%29.png\">Game {i:07} (USA).png</a>\n");
        format!("{l:<LINK$}")
    }

    impl Read for Page {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let at = self.at.load(Relaxed) as usize;
            if at >= self.n * LINK {
                return Ok(0);
            }
            // At most 7000 bytes a read, not on a link's edge.
            let want = buf.len().min(7000).min(self.n * LINK - at);
            let mut out = Vec::with_capacity(want + LINK);
            let mut i = at / LINK;
            while out.len() < (at % LINK) + want {
                out.extend_from_slice(link(i).as_bytes());
                i += 1;
            }
            buf[..want].copy_from_slice(&out[at % LINK..at % LINK + want]);
            self.at.fetch_add(want as u64, Relaxed);
            Ok(want)
        }
    }

    /// The server's listing is read as it streams in: 40 000 links (2.8 MB, arcade's size) and each name is looked at
    /// while the reading is at most a chunk past it, so the page is never whole in memory. The names kept are exactly
    /// the whole page's (`pocket_ui::covers::parse_index`), read in pieces of any size.
    #[test]
    fn the_server_s_listing_is_read_as_it_comes() {
        assert_eq!(link(3).len(), LINK);
        let at = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let ahead = Arc::new(std::sync::atomic::AtomicU64::new(0));
        let (seen, ah) = (at.clone(), ahead.clone());
        let keep = move |name: &str| {
            let i: u64 = name[5..12].parse().unwrap();
            ah.fetch_max(seen.load(Relaxed).saturating_sub((i + 1) * LINK as u64), Relaxed);
            i % 1000 == 7
        };
        let (names, listed) = index_names(Page { n: 40_000, at: at.clone() }, MAX_LIST, &keep).unwrap();
        assert!(listed);
        assert_eq!(names.len(), 40);
        assert_eq!(names[0], "Game 0000007 (USA)");
        assert!(ahead.load(Relaxed) <= 64 * 1024, "the reading ran {} bytes ahead of a name: the page was held whole", ahead.load(Relaxed));
        // The same names as the whole page's reading, in pieces of one byte to many, with links of every kind.
        let page = concat!(
            "<html><a href=\"../\">up</a> <a href=\"Advance%20Wars%20%28USA%29.png\">a</a>",
            "<a href=\"Golden%20Sun%20%28USA%2C%20Europe%29.png\">b</a><a href=\"notes.txt\">c</a>",
            "<a href=\"Pok%C3%A9mon%20-%20Emerald.png\">d</a><a href=\"Bad%2.png\"><a href=\"Last.png"
        );
        let mut want = pocket_ui::covers::parse_index(page);
        want.retain(|n| !n.starts_with("Golden"));
        for piece in [1, 2, 5, 9, 4096] {
            struct Pieces<'a>(&'a [u8], usize);
            impl Read for Pieces<'_> {
                fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
                    let n = self.0.len().min(self.1).min(buf.len());
                    buf[..n].copy_from_slice(&self.0[..n]);
                    self.0 = &self.0[n..];
                    Ok(n)
                }
            }
            let (got, listed) = index_names(Pieces(page.as_bytes(), piece), MAX_LIST, &|n: &str| !n.starts_with("Golden")).unwrap();
            assert!(listed);
            assert_eq!(got, want, "read {piece} bytes at a time");
        }
        // A page without a picture is no listing; one past the limit is no answer.
        assert_eq!(index_names(std::io::Cursor::new(b"<a href=\"x.txt\">".to_vec()), MAX_LIST, &|_: &str| true), Some((vec![], false)));
        assert_eq!(index_names(std::io::Cursor::new(page.as_bytes().to_vec()), 10, &|_: &str| true), None);
    }

    /// `names_of` never asks for a listing as one whole answer (`Remote::get`): the server's page is streamed.
    #[test]
    fn a_system_s_listing_is_never_asked_for_whole() {
        struct Streamed(Fake);
        impl Remote for Streamed {
            fn open(&self, url: &str) -> Reply {
                self.0.open(url)
            }
            fn get(&self, url: &str, _limit: u64) -> Option<Vec<u8>> {
                panic!("{url} asked for whole: a listing is read as it comes");
            }
        }
        let data = dir("streamed");
        let games = vec![("gba".to_string(), PathBuf::from("/card/Roms/GBA/Advance Wars (USA).gba"))];
        let end = fetch(&Streamed(gba_collection()), &data, &games, &|_, _| {}, &|_| {}, &|| false, &|| false);
        assert_eq!(end, Status::Done { found: 1, missing: 0 });
        std::fs::remove_dir_all(&data).unwrap();
    }

    fn gba_collection() -> Fake {
        let list = "https://thumbnails.libretro.com/Nintendo%20-%20Game%20Boy%20Advance/Named_Boxarts/";
        let html = r#"<a href="Advance%20Wars%20%28USA%29.png">x</a><a href="Golden%20Sun%20%28USA%2C%20Europe%29.png">y</a>"#;
        let mut pages = std::collections::HashMap::new();
        pages.insert(list.to_string(), html.as_bytes().to_vec());
        pages.insert(format!("{list}Advance%20Wars%20%28USA%29.png"), png());
        Fake { pages, asked: AtomicUsize::new(0), down: false }
    }

    #[test]
    fn covers_come_by_name_and_a_game_the_collection_lacks_is_never_asked_again() {
        let data = dir("fetch");
        let games = vec![("gba".to_string(), PathBuf::from("/card/Roms/GBA/Advance Wars (USA).gba")), ("gba".to_string(), PathBuf::from("/card/Roms/GBA/My Homebrew.gba"))];
        let fake = gba_collection();
        let saved = Mutex::new(Vec::new());
        let end = fetch(&fake, &data, &games, &|_, r| saved.lock().unwrap().push(r.to_path_buf()), &|_| {}, &|| false, &|| false);
        assert_eq!(end, Status::Done { found: 1, missing: 1 });
        assert_eq!(*saved.lock().unwrap(), vec![games[0].1.clone()]);
        let cover = pocket_ui::covers::cover_path(&data, "gba", &games[0].1);
        assert!(cover.is_file() && png_size(&std::fs::read(&cover).unwrap()).is_some());
        // The next start: the saved cover and the noted homebrew leave nothing to do.
        let listed: Vec<(String, PathBuf, bool)> = games.iter().map(|(s, r)| (s.clone(), r.clone(), false)).collect();
        assert!(todo(&data, &listed).is_empty());
        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn an_error_page_is_no_cover_and_a_dead_server_ends_the_run() {
        let data = dir("dead");
        let games: Vec<(String, PathBuf)> = (0..10).map(|i| ("gba".to_string(), PathBuf::from(format!("/card/Roms/GBA/Game {i}.gba")))).collect();
        let fake = Fake { pages: Default::default(), asked: AtomicUsize::new(0), down: true };
        let end = fetch(&fake, &data, &games, &|_, _| {}, &|_| {}, &|| false, &|| false);
        assert_eq!(end, Status::Unreachable);
        assert_eq!(fake.asked.load(Relaxed), 2, "the server's listing and GitHub's, then it stops");
        assert!(!data.join("covers").exists(), "nothing written, nothing noted as missing");
        std::fs::remove_dir_all(&data).unwrap();
    }

    #[test]
    fn with_wi_fi_off_or_switched_off_nothing_is_started_or_asked() {
        let data = dir("off");
        let mut b = BoxArt::default();
        let games = || vec![("gba".to_string(), PathBuf::from("/card/Roms/GBA/Advance Wars (USA).gba"))];
        let made = AtomicUsize::new(0);
        let remote = || -> Box<dyn Remote> {
            made.fetch_add(1, Relaxed);
            Box::new(gba_collection())
        };
        b.tick(true, true, &data, &|| false, crate::downloads::Batches::fake(games()), remote);
        assert_eq!((b.runs, made.load(Relaxed), b.status()), (0, 0, Status::NoWifi));
        b.next = None;
        b.tick(false, true, &data, &|| true, crate::downloads::Batches::fake(games()), || -> Box<dyn Remote> {
            panic!("switched off: no connection at all")
        });
        assert_eq!(b.runs, 0);
        assert!(!data.join("covers").exists());
        std::fs::remove_dir_all(&data).unwrap();
    }

    fn wait(b: &BoxArt) {
        let t = std::time::Instant::now();
        while b.busy() {
            assert!(t.elapsed() < std::time::Duration::from_secs(10), "the run ends");
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
    }

    /// A game whose only picture lies in `Imgs/`: nothing to do while those are shown (not one request); with Settings >
    /// pocket-ui covers only on it has no cover, so the run gets it one.
    #[test]
    fn with_own_box_art_on_a_game_with_only_an_imgs_picture_gets_a_cover() {
        let d = dir("own");
        let data = d.join("data");
        let rom = d.join("Roms/GBA/Advance Wars (USA).gba");
        std::fs::create_dir_all(d.join("Roms/GBA/Imgs")).unwrap();
        std::fs::write(&rom, b"x").unwrap();
        std::fs::write(d.join("Roms/GBA/Imgs/Advance Wars (USA).png"), png()).unwrap();
        let cover = pocket_ui::covers::cover_path(&data, "gba", &rom);
        let games = || crate::downloads::Batches::fake(vec![("gba".to_string(), rom.clone())]);
        let mut b = BoxArt::default();
        b.tick(true, true, &data, &|| true, games(), || -> Box<dyn Remote> { Box::new(gba_collection()) });
        wait(&b);
        assert_eq!(b.status(), Status::Done { found: 0, missing: 0 });
        assert!(!cover.exists(), "the Imgs/ picture is the cover");
        b.wake();
        b.tick(true, false, &data, &|| true, games(), || -> Box<dyn Remote> { Box::new(gba_collection()) });
        wait(&b);
        assert_eq!(b.status(), Status::Done { found: 1, missing: 0 });
        assert!(cover.is_file());
        assert_eq!(b.take_got(), vec![("gba".to_string(), rom.clone())]);
        // Switched off, the row says what shows: the player's pictures, or only the saved covers.
        assert_ne!(b.about(false, true), b.about(false, false));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A Mini Flip's log: "30 games without it, asking the libretro collection", then "Done { found: 0,
    /// missing: 0 }" in the same millisecond. Box art had been switched off (a stop) and on again: the stop stayed set and
    /// every later run ended before its first request, said "Done" and was started again 30 s later. A stop ends the run
    /// it stopped only; the next run asks, finds, and a finished run is not started again before the next start.
    #[test]
    fn a_stop_ends_only_the_run_it_stopped_and_the_next_run_asks() {
        let data = dir("stopped");
        let mut b = BoxArt::default();
        let games = || vec![("gba".to_string(), PathBuf::from("/card/Roms/GBA/Advance Wars (USA).gba")), ("gba".to_string(), PathBuf::from("/card/Roms/GBA/My Homebrew.gba"))];
        // Settings: Box art off (no run yet), then on again.
        b.stop();
        b.wake();
        let fake = Arc::new(gba_collection());
        struct Shared(Arc<Fake>);
        impl Remote for Shared {
            fn open(&self, url: &str) -> Reply {
                self.0.open(url)
            }
        }
        b.tick(true, true, &data, &|| true, crate::downloads::Batches::fake(games()), || -> Box<dyn Remote> {
            Box::new(Shared(fake.clone()))
        });
        wait(&b);
        assert_eq!(b.status(), Status::Done { found: 1, missing: 1 }, "the run asked the collection");
        assert!(fake.asked.load(Relaxed) >= 2);
        assert_eq!(b.take_got().len(), 1);
        // The finished run is not started again at the next ticks (before: a run every 30 s while games were left).
        b.tick(true, true, &data, &|| true, crate::downloads::Batches::fake(games()), || -> Box<dyn Remote> {
            panic!("a finished run waits for the next start")
        });
        b.tick(true, true, &data, &|| true, crate::downloads::Batches::fake(games()), || -> Box<dyn Remote> {
            panic!("a finished run waits for the next start")
        });
        assert_eq!(b.runs, 1);
        // A run stopped on its way says so, and does not count as an answer.
        let mut c = BoxArt::default();
        c.pause.store(true, Relaxed);
        c.tick(
            true,
            true,
            &data,
            &|| true,
            crate::downloads::Batches::fake(vec![("gba".to_string(), PathBuf::from("/card/Roms/GBA/Golden Sun (USA, Europe).gba"))]),
            || -> Box<dyn Remote> { Box::new(gba_collection()) },
        );
        c.stop();
        wait(&c);
        assert_eq!(c.status(), Status::Stopped { done: 0, found: 0 });
        std::fs::remove_dir_all(&data).unwrap();
    }

    /// A reader that hands out a byte or two at a time: every place a chunk can end in.
    struct Trickle(Vec<u8>, usize);

    impl Read for Trickle {
        fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
            let n = (1 + self.1 % 2).min(self.0.len() - self.1.min(self.0.len())).min(buf.len());
            buf[..n].copy_from_slice(&self.0[self.1..self.1 + n]);
            self.1 += n;
            Ok(n)
        }
    }

    #[test]
    fn github_s_listing_is_read_as_it_comes_escapes_and_all() {
        let json = r#"{"sha":"x","tree":[{"path":"Advance Wars (USA).png","mode":"100644","type":"blob"},{"path": "Kirby \"Dream\" Land (USA).png","type":"blob"},{"path":"Pokémon - Emerald Version (USA, Europe).png","type":"blob"},{"path":"readme.txt","type":"blob"}],"truncated":false}"#;
        let want = vec!["Advance Wars (USA)".to_string(), "Kirby \"Dream\" Land (USA)".to_string(), "Pokémon - Emerald Version (USA, Europe)".to_string()];
        assert_eq!(tree_names(std::io::Cursor::new(json.as_bytes().to_vec()), &|_| true), Some(want.clone()));
        assert_eq!(tree_names(Trickle(json.as_bytes().to_vec(), 0), &|_| true), Some(want));
        assert_eq!(tree_names(Trickle(json.as_bytes().to_vec(), 0), &|n| n.starts_with("Kirby")), Some(vec!["Kirby \"Dream\" Land (USA)".to_string()]));
    }

    /// The collection's own server lists nothing (it has been down for days): the names come from GitHub, the picture
    /// from its repository, a git link followed to its picture.
    #[test]
    fn with_the_server_empty_the_covers_come_from_github() {
        let data = dir("github");
        let tree = "https://api.github.com/repos/libretro-thumbnails/Nintendo_-_Game_Boy_Advance/git/trees/master:Named_Boxarts";
        let raw = "https://raw.githubusercontent.com/libretro-thumbnails/Nintendo_-_Game_Boy_Advance/master/Named_Boxarts";
        let mut pages = std::collections::HashMap::new();
        pages.insert("https://thumbnails.libretro.com/Nintendo%20-%20Game%20Boy%20Advance/Named_Boxarts/".to_string(), b"<html>Index of /</html>".to_vec());
        pages.insert(tree.to_string(), br#"{"tree":[{"path":"Advance Wars (USA).png"},{"path":"Golden Sun (USA, Europe).png"}]}"#.to_vec());
        pages.insert(format!("{raw}/Advance%20Wars%20%28USA%29.png"), png());
        pages.insert(format!("{raw}/Golden%20Sun%20%28USA%2C%20Europe%29.png"), b"Advance Wars (USA).png".to_vec());
        let fake = Fake { pages, asked: AtomicUsize::new(0), down: false };
        let games = vec![("gba".to_string(), PathBuf::from("/card/Roms/GBA/Advance Wars (USA).gba")), ("gba".to_string(), PathBuf::from("/card/Roms/GBA/Golden Sun (USA, Europe).gba"))];
        let end = fetch(&fake, &data, &games, &|_, _| {}, &|_| {}, &|| false, &|| false);
        assert_eq!(end, Status::Done { found: 2, missing: 0 });
        for (s, r) in &games {
            assert!(png_size(&std::fs::read(pocket_ui::covers::cover_path(&data, s, r)).unwrap()).is_some());
        }
        std::fs::remove_dir_all(&data).unwrap();
    }

    /// The filter keeps every name the matching could choose: the same words in another order or case, a subtitle
    /// more, the words run together; it drops the thousands that share nothing.
    #[test]
    fn the_name_filter_keeps_what_the_matching_could_choose() {
        let w = Wanted::new(["Legend of Zelda, The - The Minish Cap (USA)", "Megaman Zero", "Tetris"]);
        for keep in ["Legend of Zelda, The - The Minish Cap (USA)", "Zelda no Densetsu - Fushigi no Boushi (Japan)", "Mega Man Zero (USA)", "Megaman Battle Network (USA)", "TETRIS (World)", "Tetris DX (World)"] {
            assert!(w.wants(keep), "{keep}");
        }
        for drop in ["Advance Wars (USA)", "Golden Sun (USA, Europe)", "Kirby (Japan) (Zelda Edition)"] {
            assert!(!w.wants(drop), "{drop}");
        }
        // Whatever `pick` chooses from the whole list it chooses from the kept part too.
        let all: Vec<String> = ["Mega Man Zero (USA)", "Mega Man Zero 2 (USA)", "Legend of Zelda, The - The Minish Cap (USA)", "Tetris (World) (Rev 1)", "Advance Wars (USA)"].iter().map(|s| s.to_string()).collect();
        let kept: Vec<String> = all.iter().filter(|n| w.wants(n)).cloned().collect();
        let (full, small) = (pocket_ui::covers::Index::new(all), pocket_ui::covers::Index::new(kept));
        for stem in ["Legend of Zelda, The - The Minish Cap (USA)", "Megaman Zero", "Tetris"] {
            assert_eq!(pocket_ui::covers::pick(stem, None, &full), pocket_ui::covers::pick(stem, None, &small), "{stem}");
        }
    }

    #[test]
    fn names_with_brackets_and_commas_are_asked_for_as_the_server_names_them() {
        assert_eq!(encode("Golden Sun (USA, Europe)"), "Golden%20Sun%20%28USA%2C%20Europe%29");
    }
}
