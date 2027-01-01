//! One request, from its head to its answer: the Host check, who is asking ([`Principal`]), the CSRF and origin checks
//! of writes, the pause while a game runs, and the JSON API the page uses. The routes are listed in
//! docs/user/web-companion.md's developer notes (docs/ARCHITECTURE.md, "Web companion").
//!
//! Reads come from the files the App writes (library.json, favorites.json, recents.json, curator.json), the library as
//! `library::load` reads it (cached for five minutes, read again after an upload), gamedb, and Curator's index as the
//! App last built it. Writes go to the App (`Shared::edit`), never to those files directly, so the shelf and the
//! files never disagree.

use std::cell::RefCell;
use std::collections::HashMap;
use std::io::{BufRead, Read};
use std::net::{IpAddr, SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use serde_json::{json, Value};

use super::auth::{self, Browser, Tried};
use super::files::{self, Refused, Roots};
use super::http::{self, BadRequest, Body, Request, Response};
use super::net::{self, LocalApi, SelfNode, Whois};
use super::{assets, cover_edit, diagnostics, Edit, Shared};
use crate::library::{self, SysInfo};
use crate::library_meta::{LibraryMeta, Status};

/// The library is read again after this long (and after every upload).
const LIBRARY_FRESH: Duration = Duration::from_secs(5 * 60);
/// What tailscaled said about a peer or about this node is kept this long.
const WHOIS_FRESH: Duration = Duration::from_secs(60);
/// One new screenshot at most this often; in between, the last one is served again.
pub const SHOT_EVERY: Duration = Duration::from_secs(10);
/// Games in one list answer at most (a system of more pages through `offset`).
const PAGE: usize = 600;
/// A search lists at most this many of its best hits (after the filters).
const SEARCH_MAX: usize = 200;
/// What a pairing try that did not pair says, whatever the reason.
pub const NOT_PAIRED: &str = "That code is not right, or no code is showing. On the Pocket: Settings › Connections › Web companion › Pair a browser.";
/// A cover larger than this is not served (nor read).
const COVER_MAX: u64 = crate::covers::custom::MAX_BYTES;
/// A screenshot is a PNG of the screen at most (1240 x 1080); this is far above one.
const SHOT_MAX: u64 = 16 << 20;
/// A game's page lists this many screenshots, the newest.
const SHOTS_MAX: usize = 60;
/// Pairing tries are answered at most this often, whatever they were.
pub const PAIR_SPACING: Duration = Duration::from_secs(1);
/// A pairing try within [`PAIR_SPACING`] of the last one (status 429): not tried.
pub const PAIR_WAIT: &str = "Wait a second, then type the code again.";
/// The request line and headers must have arrived within this long (a client that sends a byte every few seconds
/// would otherwise keep a worker).
const HEAD_DEADLINE: Duration = Duration::from_secs(15);

/// What the companion asks tailscaled; tests stand in for it.
pub trait Tailnet: Send + Sync {
    fn self_node(&self) -> Option<SelfNode>;
    fn whois(&self, peer: SocketAddr) -> Option<Whois>;
}

impl Tailnet for LocalApi {
    fn self_node(&self) -> Option<SelfNode> {
        LocalApi::self_node(self).ok()
    }
    fn whois(&self, peer: SocketAddr) -> Option<Whois> {
        LocalApi::whois(self, peer).ok()
    }
}

/// The connection a request came on.
#[derive(Clone, Copy, Debug)]
pub struct Conn {
    pub peer: SocketAddr,
    pub local: SocketAddr,
    /// When the supervisor accepted it: the head's deadline counts from here, so a connection that waited in the
    /// queue has had its time.
    pub accepted: Instant,
    /// It came in on the Wi-Fi socket: a browser on the home network, which always pairs with the code (Tailscale's
    /// `whois` is never asked about it).
    pub lan: bool,
}

/// Who is asking.
#[derive(Clone, Debug, PartialEq)]
pub enum Principal {
    Browser(Browser),
    /// One of the owner's tailnet devices.
    Owner(Whois),
}

impl Principal {
    fn id(&self) -> String {
        match self {
            Principal::Browser(b) => format!("b:{}", b.id),
            Principal::Owner(w) => format!("t:{}", w.node),
        }
    }
}

/// The library as the companion lists it.
pub struct LibCache {
    pub systems: Vec<library::System>,
    /// Every game system of es_systems.cfg, also those without games: where uploads may go.
    pub info: Vec<SysInfo>,
    by_id: HashMap<String, (usize, usize)>,
    by_path: HashMap<PathBuf, (usize, usize)>,
    search: crate::search::Index,
    at: Instant,
    /// `Shared::library_epoch` when it was read.
    epoch: u64,
}

/// A game's id in the API: the first 16 hex digits of the SHA-256 of its path. Paths never travel.
pub fn game_id(path: &Path) -> String {
    use sha2::Digest;
    super::hex(&sha2::Sha256::digest(path.to_string_lossy().as_bytes())[..8])
}

impl LibCache {
    pub fn build(systems: Vec<library::System>, info: Vec<SysInfo>) -> LibCache {
        let mut by_id = HashMap::new();
        let mut by_path = HashMap::new();
        for (s, sys) in systems.iter().enumerate() {
            for (g, game) in sys.games.iter().enumerate() {
                by_id.insert(game_id(&game.path), (s, g));
                by_path.insert(game.path.clone(), (s, g));
            }
        }
        let search = crate::search::Index::build(systems.iter().enumerate().flat_map(|(s, sys)| sys.games.iter().enumerate().map(move |(g, game)| (s, g, game.name.as_str()))));
        LibCache { systems, info, by_id, by_path, search, at: Instant::now(), epoch: 0 }
    }

    pub(crate) fn game(&self, id: &str) -> Option<(usize, usize)> {
        self.by_id.get(id).copied()
    }
}

thread_local! {
    /// gamedb unpacks one system at a time and keeps it; each worker keeps its own (it is not shared across threads).
    static GAMEDB: RefCell<Option<crate::gamedb::GameDb>> = const { RefCell::new(None) };
}

/// Everything a worker needs to answer.
pub struct Ctx {
    pub shared: Arc<Shared>,
    pub(super) accounts: super::accounts::Verifier,
    pub(super) romm: Arc<Mutex<super::accounts::RommStatus>>,
    pub(super) romm_available: bool,
    pub(super) romm_net: fn() -> Box<dyn crate::romm_net::Net>,
    pub roots: Roots,
    pub tailnet: Box<dyn Tailnet>,
    /// The screen as it is now (`image::capture_screen`); tests stand in for it.
    pub screenshot: Box<dyn Fn() -> Option<crate::image::Image> + Send + Sync>,
    cache: Mutex<Option<Arc<LibCache>>>,
    stale: AtomicBool,
    whois: Mutex<HashMap<IpAddr, (Instant, Option<Whois>)>>,
    me: Mutex<Option<(Instant, Option<SelfNode>)>>,
    shot: Mutex<Option<(Instant, Arc<Vec<u8>>)>>,
    /// The play history's read function for this server; None: the one registered with `web::set_history_source`
    /// (tests stand in for it here).
    pub history: Option<super::HistorySource>,
    /// When the last pairing try came. Held while a code is checked, so tries from several connections queue up one
    /// behind the other, a second apart, whether a code is showing or not.
    wrong_code: Mutex<Option<Instant>>,
    /// The server was switched off: nothing new starts, an upload stops at its next chunk (`Server::start` puts its
    /// own flag here).
    pub stopped: Arc<AtomicBool>,
    /// The request line and headers must be in this long after the connection was accepted; a body other than an
    /// upload's this long after the head ([`HEAD_DEADLINE`]; tests make it short).
    pub deadline: Duration,
    /// `Shared::trust_epoch` when the whois answers were kept: a change of "Your Tailscale devices" drops them.
    whois_epoch: AtomicU64,
    /// Uploads in pieces under way (`/api/upload/start`); tests make their idle time short.
    pub pieces: files::Pieces<PieceUpload>,
}

/// An upload in pieces of the upload page: the file, what its end does (`kind`), and who started it (only that
/// browser or device adds to it).
pub struct PieceUpload {
    progress: super::transfer::Upload,
    part: files::Partial,
    kind: String,
    owner: String,
    /// A save or state put back in pieces (`/api/saves/upload/start`): its end is the put-back's, and a game that
    /// starts ends it instead of pausing it.
    save: Option<super::saves::PieceSave>,
    /// Target base ROM `(rom_path, game_name)` when `kind == "patch"`.
    patch_rom: Option<(PathBuf, String)>,
}

impl Ctx {
    pub fn new(shared: Arc<Shared>, roots: Roots, tailnet: Box<dyn Tailnet>) -> Ctx {
        Ctx {
            shared,
            roots,
            accounts: super::accounts::Verifier::system(),
            romm: Default::default(),
            romm_available: !crate::device::darkos_port(),
            romm_net: crate::romm_net::system,
            tailnet,
            screenshot: Box::new(|| crate::image::capture_screen(Duration::from_secs(3))),
            cache: Mutex::new(None),
            stale: AtomicBool::new(false),
            whois: Mutex::new(HashMap::new()),
            me: Mutex::new(None),
            shot: Mutex::new(None),
            history: None,
            wrong_code: Mutex::new(None),
            stopped: Arc::new(AtomicBool::new(false)),
            deadline: HEAD_DEADLINE,
            whois_epoch: AtomicU64::new(0),
            pieces: files::Pieces::default(),
        }
    }

    /// The library, read now if it is older than five minutes or an upload changed it. One reader at a time.
    pub fn library(&self) -> Arc<LibCache> {
        let mut guard = self.cache.lock().unwrap();
        // A game hidden, shown again or deleted on the Pocket (`Shared::library_changed`) makes it stale at once.
        let epoch = self.shared.library_epoch.load(Ordering::Relaxed);
        let fresh = guard.as_ref().is_some_and(|c| c.at.elapsed() < LIBRARY_FRESH && c.epoch == epoch) && !self.stale.load(Ordering::Relaxed);
        if !fresh {
            self.stale.store(false, Ordering::Relaxed);
            let es = &self.shared.es_systems;
            // Without the games hidden on the Pocket, as the shelf (`library::load_shown`).
            let systems = library::load_shown(es, &self.shared.data_dir).unwrap_or_default();
            let info = library::all_systems(es).unwrap_or_default();
            let mut lib = LibCache::build(systems, info);
            lib.epoch = epoch;
            *guard = Some(Arc::new(lib));
        }
        guard.as_ref().unwrap().clone()
    }

    /// Returns the last loaded library cache without triggering a scan (safe while a game runs).
    pub(crate) fn cached_library(&self) -> Option<Arc<LibCache>> {
        self.cache.lock().unwrap().clone()
    }

    /// Uses a library built elsewhere (tests).
    pub fn set_library(&self, lib: LibCache) {
        *self.cache.lock().unwrap() = Some(Arc::new(lib));
    }

    /// This node, from tailscaled (kept a minute).
    pub fn me(&self) -> Option<SelfNode> {
        let mut guard = self.me.lock().unwrap();
        if let Some((at, me)) = guard.as_ref() {
            if at.elapsed() < WHOIS_FRESH {
                return me.clone();
            }
        }
        let me = self.tailnet.self_node();
        if let Some(n) = &me {
            let short = n.dns_name.split('.').next().filter(|s| !s.is_empty()).unwrap_or(&n.hostname).to_string();
            *self.shared.tailnet_name.lock().unwrap() = Some(short).filter(|s| !s.is_empty());
        }
        *guard = Some((Instant::now(), me.clone()));
        me
    }

    fn whois(&self, peer: SocketAddr) -> Option<Whois> {
        let mut guard = self.whois.lock().unwrap();
        let epoch = self.shared.trust_epoch.load(Ordering::Relaxed);
        if self.whois_epoch.swap(epoch, Ordering::Relaxed) != epoch {
            guard.clear();
        }
        if let Some((at, w)) = guard.get(&peer.ip()) {
            if at.elapsed() < WHOIS_FRESH {
                return w.clone();
            }
        }
        if guard.len() > 256 {
            guard.clear();
        }
        let w = self.tailnet.whois(peer);
        guard.insert(peer.ip(), (Instant::now(), w.clone()));
        w
    }

    /// Who is asking: a paired browser by its cookie, else (when the player allows it, and only over Tailscale) the
    /// owner's tailnet device.
    pub fn principal(&self, conn: &Conn, req: &Request) -> Option<Principal> {
        // Every cookie of that name is tried: one set for a wider domain by another site can't hide the real one.
        for token in req.cookies(auth::COOKIE) {
            if let Some(b) = self.shared.sessions.lock().unwrap().check(token) {
                return Some(Principal::Browser(b));
            }
        }
        if self.shared.prefs().trust_tailnet && !conn.lan {
            let me = self.me()?;
            let peer = self.whois(conn.peer)?;
            if net::owner_allows(&me, &peer) {
                return Some(Principal::Owner(peer));
            }
        }
        None
    }

    #[cfg(not(feature = "brick"))]
    fn host_ok(&self, req: &Request) -> bool {
        let Some(host) = req.host() else { return false };
        let listening = self.shared.listening.lock().unwrap().clone();
        let mut names = self.me().map(|m| m.names()).unwrap_or_default();
        names.extend(self.shared.lan_name.lock().unwrap().clone());
        net::host_allowed(&host, &names, &listening)
    }

    #[cfg(feature = "brick")]
    fn host_ok(&self, req: &Request) -> bool {
        let Some(host) = req.host() else { return false };
        let mut listening = self.shared.listening.lock().unwrap().clone();
        let me = self.me();
        let mut names = me.as_ref().map(|m| m.names()).unwrap_or_default();
        names.extend(self.shared.lan_name.lock().unwrap().clone());
        // The node's own tailnet addresses: on the Brick's userspace Tailscale the socket listens on 127.0.0.1 and the browser comes by 100.x.
        listening.extend(me.iter().flat_map(|m| m.addrs.iter().map(|a| SocketAddr::new(*a, 0))));
        net::host_allowed(&host, &names, &listening)
    }
}

/// The socket as the request is read from it: until the head is in, every read must end before `until` (a client
/// that trickles a byte every few seconds is cut off); then reads may wait a minute each (a phone on a weak network
/// pauses in the middle of an upload).
struct Timed {
    stream: TcpStream,
    until: Option<Instant>,
}

impl Read for Timed {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let wait = match self.until {
            Some(until) => until.checked_duration_since(Instant::now()).filter(|d| !d.is_zero()).ok_or(std::io::ErrorKind::TimedOut)?,
            None => Duration::from_secs(60),
        };
        self.stream.set_read_timeout(Some(wait))?;
        self.stream.read(buf)
    }
}

/// A single read can include the headers and a password. Own the read-ahead buffer so even
/// rejected or truncated requests wipe it on drop. Large uploads still read straight into their destination.
struct RequestReader<R> {
    inner: R,
    bytes: zeroize::Zeroizing<Vec<u8>>,
    pending: std::ops::Range<usize>,
}

impl<R: Read> BufRead for RequestReader<R> {
    fn fill_buf(&mut self) -> std::io::Result<&[u8]> {
        if self.pending.is_empty() {
            self.pending = 0..self.inner.read(&mut self.bytes)?;
        }
        Ok(&self.bytes[self.pending.clone()])
    }

    fn consume(&mut self, amount: usize) {
        self.pending.start += amount.min(self.pending.len());
    }
}

impl<R: Read> Read for RequestReader<R> {
    fn read(&mut self, out: &mut [u8]) -> std::io::Result<usize> {
        if out.is_empty() {
            return Ok(0);
        }
        if self.pending.is_empty() && out.len() >= self.bytes.len() {
            return self.inner.read(out);
        }
        let count = self.fill_buf()?.read(out)?;
        self.consume(count);
        Ok(count)
    }
}

/// Answers one connection: reads the request, answers it, closes.
pub fn handle(ctx: &Ctx, conn: &Conn, stream: TcpStream) {
    let _ = stream.set_write_timeout(Some(Duration::from_secs(30)));
    let Ok(read_half) = stream.try_clone() else { return };
    // From the moment it was accepted: time spent waiting in the queue counts.
    let mut reader = RequestReader {
        inner: Timed { stream: read_half, until: Some(conn.accepted + ctx.deadline) },
        bytes: zeroize::Zeroizing::new(vec![0; http::MAX_HEAD]),
        pending: 0..0,
    };
    let mut writer = stream;
    let t0 = Instant::now();
    let (resp, head_only, line) = match http::read_head(&mut reader) {
        Ok(req) => {
            // A game-file upload can take hours (a minute per read at most). Other requests, including cover
            // uploads, have the same short deadline as the head so slow bodies cannot keep a worker.
            reader.inner.until = if req.method == "POST" && matches!(req.path.as_str(), "/api/upload" | "/api/upload/part" | "/api/saves/upload" | "/api/table/upload" | "/api/migration/bundle") { None } else { Some(Instant::now() + ctx.deadline) };
            let resp = respond(ctx, conn, &req, &mut reader);
            let path = if req.path.starts_with("/api/accounts") { "/api/accounts" } else { &req.path };
            (resp, req.method == "HEAD", Some(format!("{} {path}", req.method)))
        }
        Err(BadRequest::Closed) => return,
        Err(e) => (Response::error(e.status(), "Bad request"), false, None),
    };
    ctx.shared.requests.fetch_add(1, Ordering::Relaxed);
    // The log names the route and the outcome, never a cookie, a code, a query or an address.
    // A piece that went through is not a line of its own (a 1.6 GB disc is 200 of them): the upload logs its start and end.
    if resp.status >= 400 || line.as_deref().is_some_and(|l| l.contains("/api/") && !l.ends_with("/api/status") && !l.ends_with("/api/upload/part")) {
        println!("web: {} {} ({} ms)", line.as_deref().unwrap_or("?"), resp.status, t0.elapsed().as_millis());
    }
    if http::write_response(&mut writer, &resp, head_only).is_ok() {
        // A refused upload's body may still be on its way: read a little of it, so that closing does not reset the
        // connection before the browser has read why (it would only say the connection broke off).
        let _ = writer.shutdown(std::net::Shutdown::Write);
        reader.inner.until = Some(Instant::now() + Duration::from_secs(1));
        let mut rest = (&mut reader).take(1 << 20);
        while let Ok(bytes) = rest.fill_buf() {
            let n = bytes.len();
            if n == 0 {
                break;
            }
            rest.consume(n);
        }
    }
}

/// Requests that are answered while a game runs: they cost next to nothing (the screenshot is rate-limited).
fn small(path: &str) -> bool {
    matches!(
        path,
        "/api/session"
            | "/api/status"
            | "/api/screenshot"
            | "/api/pair"
            | "/api/table"
            | "/api/table/manual"
            | "/api/table/guide"
            | "/api/table/note"
            | "/api/table/upload"
    )
}

/// A write from this page, not from another site: `Sec-Fetch-Site` same-origin (or absent, older browsers) and an
/// `Origin`, when sent, of the host asked for.
fn same_origin(req: &Request) -> bool {
    if let Some(site) = req.header("sec-fetch-site") {
        if site != "same-origin" {
            return false;
        }
    }
    match req.header("origin") {
        None => true,
        Some(origin) => {
            let host = origin.strip_prefix("http://").or_else(|| origin.strip_prefix("https://")).unwrap_or("");
            let probe = Request { headers: vec![("host".into(), host.to_string())], ..Request::default() };
            // The port too: another program on the same address (Android's 8080 beside anything else) is another site.
            probe.host().is_some() && probe.host() == req.host() && port_of(host) == req.header("host").map_or(80, port_of)
        }
    }
}

/// The port of a Host header or an origin's authority ("192.168.1.42:8080"); 80 when none is written.
fn port_of(authority: &str) -> u16 {
    let after = match authority.trim().strip_prefix('[') {
        Some(rest) => rest.split_once(']').map_or("", |(_, tail)| tail),
        None => authority.trim().rsplit_once(':').map_or("", |(_, p)| p).split('/').next().unwrap_or(""),
    };
    let digits = after.trim_start_matches(':');
    if digits.is_empty() || !digits.bytes().all(|b| b.is_ascii_digit()) {
        return 80;
    }
    digits.parse().unwrap_or(0)
}

pub fn respond(ctx: &Ctx, conn: &Conn, req: &Request, body: &mut impl BufRead) -> Response {
    if !ctx.host_ok(req) {
        return Response::error(421, "Open the companion with the Pocket's own name or address.");
    }
    let (m, path) = (req.method.as_str(), req.path.as_str());
    if !matches!(m, "GET" | "HEAD" | "POST") {
        return Response::error(405, "Not allowed.");
    }
    if m != "POST" {
        if let Some((ty, bytes, keep)) = assets::find(path) {
            let mut r = if matches!(path, "/" | "/index.html" | "/table") {
                Response::new(200, ty, assets::index(crate::update::app_version()).into_bytes())
            } else {
                Response { status: 200, content_type: ty, headers: Vec::new(), body: Body::Static(bytes) }
            };
            if keep {
                r = r.with("Cache-Control", "public, max-age=31536000, immutable");
            }
            return r;
        }
    }
    // The API answers this page only: a write, and any API request a modern browser marks as coming from another
    // site, is refused (another site's page can't read the answers anyway, but must not cause a screenshot either).
    if (m == "POST" || path.starts_with("/api/")) && !same_origin(req) {
        return Response::error(403, "Refused: the request did not come from this page.");
    }
    let who = ctx.principal(conn, req);
    match (m, path) {
        ("POST", "/api/pair") => return pair(ctx, conn, req, body),
        (_, "/api/session") => return session(ctx, who.as_ref()),
        // The page's texts in the Pocket's language: before pairing too (`texts.rs`).
        (_, "/api/texts") => return super::texts::answer(),
        _ => {}
    }
    let Some(who) = who else {
        return Response::error(401, "Pair this browser first.");
    };
    if m == "POST" && !ctx.shared.sessions.lock().unwrap().csrf_ok(&who.id(), req.header("x-csrf-token")) {
        return Response::error(403, "Refused: the page is out of date. Reload it.");
    }
    // A piece of an upload already under way waits inside its request while a game runs (`files::Gate`), as a whole
    // upload does: the page sees no difference.
    if ctx.shared.playing() && !small(path) && !(m == "POST" && matches!(path, "/api/upload/part" | "/api/upload/cancel")) {
        return playing_response();
    }
    let r = match (m, path) {
        (_, "/api/status") => Ok(status(ctx)),
        ("GET" | "HEAD", "/api/accounts") => Ok(super::accounts::status(ctx)),
        ("POST", "/api/accounts/romm" | "/api/accounts/romm/cancel" | "/api/accounts/romm/logout") => super::accounts::romm_change(ctx, req, body),
        ("POST", "/api/accounts/retroachievements" | "/api/accounts/retroachievements/logout"
            | "/api/accounts/screenscraper" | "/api/accounts/screenscraper/logout") => super::accounts::change(ctx, req, body),
        (_, "/api/table") => Ok(super::table::show(ctx, req)),
        ("GET" | "HEAD", "/api/table/manual") => super::table::manual_page(ctx, req),
        ("GET" | "HEAD", "/api/table/guide") => super::table::guide_text(ctx, req),
        ("POST", "/api/table/note") => super::table::save_note(ctx, req, body),
        ("POST", "/api/table/upload") => super::table::upload_guide(ctx, req, body),
        (_, "/api/library") => Ok(library_overview(ctx)),
        (_, "/api/games") => games(ctx, req),
        (_, "/api/game") => game(ctx, req),
        ("GET" | "HEAD", "/api/cover") => cover(ctx, req),
        ("POST", "/api/cover/change") => cover_edit::change(ctx, req, body, false),
        ("POST", "/api/cover/reset") => cover_edit::change(ctx, req, body, true),
        ("GET" | "HEAD", "/api/themes") => Ok(super::customize::list_themes(ctx)),
        ("POST", "/api/themes/upload") => super::customize::upload_theme(ctx, req, body),
        ("POST", "/api/themes/delete") => super::customize::delete_theme(ctx, req, body),
        ("GET" | "HEAD", "/api/frames") => Ok(super::customize::list_frames(ctx)),
        ("POST", "/api/frames/upload") => super::customize::upload_frame(ctx, req, body),
        ("POST", "/api/frames/delete") => super::customize::delete_frame(ctx, req, body),
        ("GET" | "HEAD", "/api/diagnostics") => Ok(diagnostics::download(&ctx.shared.data_dir)),
        ("GET" | "HEAD", "/api/diagnostics/status") => Ok(diagnostics::status(&ctx.shared.data_dir)),
        (_, "/api/shot") => shot(ctx, req),
        (_, "/api/album") => Ok(super::media::list(ctx)),
        (_, "/api/album/photo") => super::media::photo(ctx, req),
        (_, "/api/media/zip") => super::media::zip(ctx, req),
        ("POST", "/api/album/delete") => super::media::delete_photo(ctx, req, body),
        ("POST", "/api/shot/delete") => super::media::delete_shot(ctx, req, body),
        (_, "/api/update") => Ok(super::updates::status(ctx)),
        ("POST", "/api/update/check") => super::updates::check(ctx),
        ("POST", "/api/update/install") => super::updates::install(ctx, req, body),
        (_, "/api/stats") => Ok(stats(ctx)),
        (_, "/api/battery") => Ok(battery(ctx)),
        (_, "/api/screenshot") => Ok(screenshot(ctx)),
        (_, "/api/uploads") => Ok(uploads(ctx)),
        ("POST", "/api/patch/match") => Ok(super::patches::match_request(ctx, req, body)),
        ("POST", "/api/upload/check") => Ok(upload_check(ctx, req)),
        ("POST", "/api/upload") => Ok(upload(ctx, req, body)),
        ("POST", "/api/upload/start") => Ok(upload_start(ctx, req, &who)),
        ("POST", "/api/upload/part") => Ok(upload_part(ctx, req, body, &who)),
        ("POST", "/api/upload/cancel") => Ok(upload_cancel(ctx, req, &who)),
        ("POST", "/api/logout") => Ok(logout(ctx, &who)),
        // Saves and states, Pocket Sync (`saves.rs`, `pockets.rs`). Android's player keeps saves in its own folder
        // (`pocket_sync::Layout::android`), not beside the games: there the lists say so and nothing is read or written.
        (_, p) if p.starts_with("/api/saves") && crate::device::android_profile() => android_saves(p),
        (_, "/api/saves") => super::saves::list(ctx, req),
        (_, "/api/saves/file") => super::saves::download(ctx, req),
        (_, "/api/saves/zip") => super::saves::zip_of(ctx, req),
        (_, "/api/saves/all") => Ok(super::saves::summary(ctx)),
        ("POST", "/api/saves/check") => super::saves::check(ctx, req),
        ("POST", "/api/saves/upload") => Ok(super::saves::upload(ctx, req, body)),
        ("POST", "/api/saves/upload/start") => Ok(saves_upload_start(ctx, req, &who)),
        (_, p) if p.starts_with("/api/migration/") && crate::device::android_profile() => Err(Response::error(400, "Migration bundles are only available on Linux handhelds.")),
        ("GET" | "HEAD", "/api/migration/bundle.zip") => super::migration_bundle::download(ctx),
        ("POST", "/api/migration/bundle") => Ok(super::migration_bundle::restore(ctx, req, body)),
        (_, "/api/pockets") => Ok(Response::json(200, &super::pockets::overview(ctx))),
        ("GET" | "HEAD", "/api/lens") => super::lens::vocabulary(ctx, req),
        ("POST", "/api/lens/query") => super::lens::query(ctx, req, body),
        ("POST", "/api/lens/games") => super::lens::games(ctx, req, body),
        ("POST", "/api/lens/shelf") => super::lens::save(ctx, req, body),
        ("POST", "/api/lens/saved") => super::lens::saved(ctx, req, body),
        ("POST", p) if p.starts_with("/api/") => edit(ctx, p, req, body),
        _ => Err(Response::error(404, "Not found.")),
    };
    r.unwrap_or_else(|e| e)
}

// --- session and pairing -----------------------------------------------------------------------------------------

fn session(ctx: &Ctx, who: Option<&Principal>) -> Response {
    // Before pairing, only what the page needs to greet: not whether a code is on the Pocket's screen now.
    let base = json!({ "version": crate::update::app_version(), "playing": ctx.shared.playing() });
    let Some(who) = who else {
        return Response::json(200, &json!({ "signedIn": false, "info": base }));
    };
    let csrf = ctx.shared.sessions.lock().unwrap().csrf(&who.id());
    let (via, name) = match who {
        Principal::Browser(b) => ("paired", b.name.clone()),
        Principal::Owner(w) => ("tailscale", if w.login.is_empty() { w.device.clone() } else { w.login.clone() }),
    };
    Response::json(200, &json!({ "signedIn": true, "via": via, "name": name, "csrf": csrf, "info": base }))
}

fn pair(ctx: &Ctx, conn: &Conn, req: &Request, body: &mut impl Read) -> Response {
    let v = match json_body(req, body) {
        Ok(v) => v,
        Err(e) => return e,
    };
    // At most one try a second, for everybody (also from several connections at once), whether a code is showing or
    // not; five wrong ones end the code anyway. A try within the second is turned away at once, without being tried
    // and without sleeping: no worker waits on the gate, so the three workers never starve behind tries.
    let now = Instant::now();
    {
        let mut gate = ctx.wrong_code.lock().unwrap();
        if gate.is_some_and(|at| now.saturating_duration_since(at) < PAIR_SPACING) {
            return Response::error(429, PAIR_WAIT).with("Retry-After", "1");
        }
        *gate = Some(now);
    }
    let code = v.get("code").and_then(|c| c.as_str()).unwrap_or("");
    let tried = auth::try_code(&mut ctx.shared.pairing.lock().unwrap(), code, now);
    match tried {
        Tried::Paired => {
            let mut name = auth::browser_name(req.header("user-agent").unwrap_or(""));
            if let Some(w) = Some(conn).filter(|c| !c.lan).and_then(|c| ctx.whois(c.peer)).filter(|w| !w.device.is_empty()) {
                name = format!("{name} ({})", w.device);
            }
            let token = ctx.shared.sessions.lock().unwrap().pair(&name);
            ctx.shared.notify();
            match token {
                Ok(token) => {
                    println!("web: a browser was paired ({name})");
                    Response::json(200, &json!({ "ok": true, "name": name })).with("Set-Cookie", &format!("{}={token}; HttpOnly; SameSite=Strict; Path=/; Max-Age={}", auth::COOKIE, auth::SESSION_LIFETIME.as_secs()))
                }
                Err(_) => Response::error(500, "The Pocket could not save the pairing. Try again."),
            }
        }
        // The same answer whether the code was wrong or none is showing, and no count of tries: nobody learns from it
        // when a code appears.
        Tried::Wrong => {
            ctx.shared.notify();
            Response::error(403, NOT_PAIRED)
        }
        Tried::NoCode => Response::error(403, NOT_PAIRED),
    }
}

fn logout(ctx: &Ctx, who: &Principal) -> Response {
    if let Principal::Browser(b) = who {
        ctx.shared.sessions.lock().unwrap().revoke(&b.id);
        ctx.shared.notify();
    }
    Response::json(200, &json!({ "ok": true })).with("Set-Cookie", &format!("{}=; HttpOnly; SameSite=Strict; Path=/; Max-Age=0", auth::COOKIE))
}

// --- reading ---------------------------------------------------------------------------------------------------

pub(crate) fn json_body(req: &Request, body: &mut impl Read) -> Result<Value, Response> {
    let bytes = http::read_body(body, req, http::MAX_JSON).map_err(|s| Response::error(s, if s == 413 { "That request is too large." } else { "The request was cut off." }))?;
    serde_json::from_slice(&bytes).map_err(|_| Response::error(400, "Bad request."))
}

pub(super) fn playing_response() -> Response {
    Response::json(503, &json!({ "error": "A game is running. The companion waits until it ends.", "playing": true })).with("Retry-After", "10")
}

fn status(ctx: &Ctx) -> Response {
    let now = ctx.shared.now_playing.lock().unwrap().clone();
    // The system's full name from the library when it was read already: status never reads it (it answers in games).
    let cached = ctx.cache.lock().unwrap().clone();
    let playing = now.map(|n| {
        let full = cached.as_ref().and_then(|c| c.systems.iter().find(|s| crate::region_pairs::same_shelf(&s.name, &n.system)).map(|s| s.fullname.clone())).unwrap_or_else(|| n.system.clone());
        json!({ "id": game_id(&n.path), "name": n.name, "system": n.system, "systemName": full, "stripe": stripe(&n.system), "since": n.since })
    });
    Response::json(200, &json!({ "playing": playing, "gameRunning": ctx.shared.playing(), "screenscraperEnabled": ctx.shared.screenscraper_permission().is_some(), "lens": ctx.shared.curator.lock().unwrap().status() }))
}

/// What the player said about games, read from the App's files.
pub(super) struct Player {
    meta: LibraryMeta,
    favorites: std::collections::HashSet<PathBuf>,
    recents: HashMap<PathBuf, (u64, u64)>,
}

pub(super) fn player(data_dir: &Path) -> Player {
    Player {
        meta: LibraryMeta::load(data_dir),
        favorites: crate::favorites::Favorites::load(data_dir).list.into_iter().map(|f| f.path).collect(),
        recents: crate::recents::Recents::load(data_dir).list.into_iter().map(|r| (r.path, (r.last_played, r.play_secs))).collect(),
    }
}

fn status_key(s: Status) -> &'static str {
    match s {
        Status::NotStarted => "not_started",
        Status::Playing => "playing",
        Status::Paused => "paused",
        Status::Completed => "completed",
        Status::Dropped => "dropped",
    }
}

fn parse_status(s: &str) -> Option<Status> {
    Status::ALL.into_iter().find(|st| status_key(*st) == s)
}

fn row(ctx: &Ctx, lib: &LibCache, p: &Player, s: usize, g: usize) -> Value {
    let sys = &lib.systems[s];
    let game = &sys.games[g];
    row_of(ctx, p, (&sys.name, &sys.fullname), &game.path, &game.name)
}

/// A game's row in any list; `system`: its id and its full name.
pub(super) fn row_of(ctx: &Ctx, p: &Player, (system, fullname): (&str, &str), path: &Path, name: &str) -> Value {
    let m = p.meta.get(path);
    let (last, recent_secs) = p.recents.get(path).copied().unwrap_or((0, 0));
    let (cover, cover_custom) = cover_edit::describe(&ctx.shared.data_dir, system, path);
    json!({
        "id": game_id(path),
        "name": name,
        "system": system,
        "systemName": fullname,
        "stripe": stripe(system),
        "cover": cover.is_some(),
        "coverRevision": cover,
        "coverCustom": cover_custom,
        "favorite": p.favorites.contains(path),
        "status": status_key(m.status),
        "sessions": m.sessions,
        "secs": m.secs.max(recent_secs),
        "lastPlayed": last,
        "stickers": m.stickers,
        "rating": m.rating,
    })
}

/// The system's edge stripe on the shelf, as CSS ("#c8102e").
pub(crate) fn stripe(system: &str) -> String {
    format!("#{:06x}", crate::bezel::system_colour(system) & 0xff_ffff)
}

fn library_overview(ctx: &Ctx) -> Response {
    let lib = ctx.library();
    let p = player(&ctx.shared.data_dir);
    let systems: Vec<Value> = lib.systems.iter().map(|s| json!({ "id": s.name, "name": s.fullname, "games": s.games.len(), "stripe": stripe(&s.name) })).collect();
    let mut counts: HashMap<u32, usize> = HashMap::new();
    for (path, m) in p.meta.games() {
        if lib.by_path.contains_key(Path::new(&path)) {
            for id in m.stickers {
                *counts.entry(id).or_default() += 1;
            }
        }
    }
    let stickers: Vec<Value> = p.meta.stickers().iter().map(|s| json!({ "id": s.id, "name": s.name, "pinned": s.pinned, "games": counts.get(&s.id).copied().unwrap_or(0) })).collect();
    let curator = ctx.shared.curator.lock().unwrap().clone();
    let favorites = lib.by_path.keys().filter(|p2| p.favorites.contains(*p2)).count();
    // How many games of the library have each play status (for the library's "By status" lists).
    let mut by_status: HashMap<&'static str, usize> = Status::ALL.iter().map(|st| (status_key(*st), 0)).collect();
    for path in lib.by_path.keys() {
        *by_status.entry(status_key(p.meta.status(path))).or_default() += 1;
    }
    Response::json(
        200,
        &json!({
            "systems": systems,
            "favorites": favorites,
            "statuses": by_status,
            "games": lib.by_path.len(),
            "stickers": stickers,
            "shelves": curator.list(),
            "shelvesReady": curator.index.is_some(),
            // The pictures of the player's own shelf (Settings → Screen & sound → Screenshots → "My shelf as a picture"), newest
            // first: only the time of each, served by `/api/shot?shelf=1&at=`.
            "shelfPictures": crate::screenshot::list(&ctx.roots.screenshots, crate::share_shelf::FOLDER, crate::share_shelf::NAME).into_iter().take(SHOTS_MAX).map(|e| e.at).collect::<Vec<_>>(),
            "noteMax": crate::library_meta::NOTE_MAX,
            "shelfMax": crate::curator::prefs::SHELF_NAME_MAX,
        }),
    )
}

fn games(ctx: &Ctx, req: &Request) -> Result<Response, Response> {
    let lib = ctx.library();
    let p = player(&ctx.shared.data_dir);
    let offset: usize = req.query("offset").and_then(|o| o.parse().ok()).unwrap_or(0);
    let (title, list): (String, Vec<(usize, usize)>) = if let Some(id) = req.query("system") {
        let s = lib.systems.iter().position(|s| crate::region_pairs::same_shelf(&s.name, &id)).ok_or_else(|| Response::error(404, "No such system."))?;
        (lib.systems[s].fullname.clone(), (0..lib.systems[s].games.len()).map(|g| (s, g)).collect())
    } else if req.query("favorites").is_some() {
        let mut l: Vec<(usize, usize)> = p.favorites.iter().filter_map(|f| lib.by_path.get(f).copied()).collect();
        l.sort_by_key(|&(s, g)| lib.systems[s].games[g].name.to_lowercase());
        ("Favourites".into(), l)
    } else if let Some(id) = req.query("sticker").and_then(|s| s.parse::<u32>().ok()) {
        let name = p.meta.stickers().iter().find(|s| s.id == id).map(|s| s.name.clone()).ok_or_else(|| Response::error(404, "No such sticker."))?;
        let mut l: Vec<(usize, usize)> = p.meta.games().iter().filter(|(_, m)| m.stickers.contains(&id)).filter_map(|(path, _)| lib.by_path.get(Path::new(path)).copied()).collect();
        l.sort_by_key(|&(s, g)| lib.systems[s].games[g].name.to_lowercase());
        (name, l)
    } else if let Some(i) = req.query("shelf").and_then(|s| s.parse::<usize>().ok()) {
        let curator = ctx.shared.curator.lock().unwrap().clone();
        let shelf = curator.shelves.get(i).map(|s| &s.shelf).ok_or_else(|| Response::error(404, "No such shelf."))?;
        let ix = curator.index.as_ref().ok_or_else(|| Response::error(503, "Curator is still reading the library. Try again in a moment."))?;
        let bits = ix.matches(&shelf.lens);
        // In the shelf's own order, as on the Pocket.
        let l = ix.sorted(&bits, curator.merge, shelf.order).into_iter().filter_map(|g| lib.by_path.get(&ix.game(g).path).copied()).collect();
        (shelf.name.clone(), l)
    } else if let Some(q) = req.query("q") {
        let q: String = q.chars().take(80).collect();
        let hits = lib.search.search(&q, &|_| true);
        // The filters first, then the best SEARCH_MAX: a game that matches both is never lost behind other hits.
        let hits = filter(req, &lib, &p, hits.into_iter().map(|h| (h.system, h.game)).collect())?;
        (format!("“{q}”"), hits.into_iter().take(SEARCH_MAX).collect())
    } else if req.query("all").is_some() || filtered(req) {
        // All games (`all=1`, or filters alone): every game of the library the filters keep, by name; filtered before
        // the sort, so only what is shown is sorted. Pages of PAGE follow with `offset`.
        let all: Vec<(usize, usize)> = lib.systems.iter().enumerate().flat_map(|(s, sys)| (0..sys.games.len()).map(move |g| (s, g))).collect();
        let mut l = filter(req, &lib, &p, all)?;
        l.sort_by_cached_key(|&(s, g)| lib.systems[s].games[g].name.to_lowercase());
        ("All games".into(), l)
    } else {
        return Err(Response::error(400, "Which list?"));
    };
    // Every list is filtered before its page is cut (a search and all games were filtered above already, before their
    // cap and sort; filtering again keeps them as they are).
    let list = filter(req, &lib, &p, list)?;
    let total = list.len();
    let rows: Vec<Value> = list.into_iter().skip(offset).take(PAGE).map(|(s, g)| row(ctx, &lib, &p, s, g)).collect();
    Ok(Response::json(200, &json!({ "title": title, "total": total, "offset": offset, "games": rows })))
}

/// The saves' answers in Android's handheld view: the two lists say `android` (the page names Settings › System › Save
/// backup instead), every download and upload is refused.
fn android_saves(path: &str) -> Result<Response, Response> {
    match path {
        "/api/saves" | "/api/saves/all" => Ok(Response::json(200, &json!({ "android": true }))),
        _ => Err(Response::error(409, "On Android, back up saves on the Pocket: Settings › System › Save backup.")),
    }
}

/// Whether the request narrows its list: `st` (a play status), `fav=1` (favourites only) or `find` (words in the name).
fn filtered(req: &Request) -> bool {
    req.query("st").is_some_and(|v| !v.is_empty()) || req.query("fav") == Some("1") || req.query("find").is_some_and(|v| !v.trim().is_empty())
}

/// Narrows any list of `/api/games` (a system, a shelf, a search, or all games) by play status, favourites and words in the
/// name, keeping its order. An unknown status is refused, never read as "any".
fn filter(req: &Request, lib: &LibCache, p: &Player, list: Vec<(usize, usize)>) -> Result<Vec<(usize, usize)>, Response> {
    let status = match req.query("st").filter(|v| !v.is_empty()) {
        Some(k) => Some(parse_status(k).ok_or_else(|| Response::error(400, "Unknown status."))?),
        None => None,
    };
    let fav = req.query("fav") == Some("1");
    let words: Vec<String> = req.query("find").unwrap_or("").chars().take(80).collect::<String>().to_lowercase().split_whitespace().map(str::to_string).collect();
    if status.is_none() && !fav && words.is_empty() {
        return Ok(list);
    }
    Ok(list
        .into_iter()
        .filter(|&(s, g)| {
            let game = &lib.systems[s].games[g];
            status.is_none_or(|st| p.meta.status(&game.path) == st)
                && (!fav || p.favorites.contains(&game.path))
                && (words.is_empty() || {
                    let name = game.name.to_lowercase();
                    words.iter().all(|w| name.contains(w.as_str()))
                })
        })
        .collect())
}

fn game(ctx: &Ctx, req: &Request) -> Result<Response, Response> {
    let lib = ctx.library();
    let (s, g) = req.query("id").and_then(|id| lib.game(id)).ok_or_else(|| Response::error(404, "That game is not on the Pocket any more."))?;
    let p = player(&ctx.shared.data_dir);
    let sys = &lib.systems[s];
    let gm = &sys.games[g];
    let mut v = row(ctx, &lib, &p, s, g);
    let meta = p.meta.get(&gm.path);
    v["note"] = json!(meta.note);
    v["file"] = json!(gm.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default());
    let stem = gm.path.file_stem().and_then(|s| s.to_str()).unwrap_or_default().to_string();
    // The name the game's checksum gave (`rom_id`), as the card matches it.
    let identified = crate::rom_id::known(&ctx.shared.data_dir, &[(sys.name.clone(), gm.path.clone())]).remove(&gm.path);
    let info = GAMEDB.with(|db| {
        let mut db = db.borrow_mut();
        db.get_or_insert_with(crate::gamedb::GameDb::embedded).resolve_rom(&sys.name, &stem, identified.as_deref(), meta.choice.as_ref())
    });
    if let Some(i) = info {
        v["facts"] = json!({
            "title": i.label,
            "year": i.year,
            "developers": i.developers,
            "publishers": i.publishers,
            "genres": i.genres,
            "series": i.series,
            "players": i.players,
            "modes": i.modes,
        });
    }
    // The game's screenshots (HOME + A in a game), newest first: only the time of each, never a path (`/api/shot`).
    // The collection's pictures of it, when there are some and they are wanted: which kinds (`/api/cover?kind=`).
    if crate::settings::game_pictures(&ctx.shared.data_dir) {
        let kinds: Vec<&str> = [(crate::game_pictures::Kind::Snap, "snap"), (crate::game_pictures::Kind::Title, "title")]
            .into_iter()
            .filter(|(k, _)| crate::game_pictures::path(&ctx.shared.data_dir, *k, &sys.name, &gm.path).is_file())
            .map(|(_, name)| name)
            .collect();
        v["pictures"] = json!(kinds);
    }
    // "Delete from the card": what it frees, as the Pocket's sheet says it; absent where games can't be deleted
    // (dArkOS's read-only view, Android), so the page offers no button there.
    if crate::game_files::can_delete(&gm.path) {
        let saves_dir = ctx.roots.saves.as_ref().and_then(|_| super::saves::save_dir(&ctx.roots, &gm.path));
        let own_sys = sys.own_id(&gm.path);
        let states_ci = crate::save_history::path_may_be_case_insensitive(&ctx.roots.states);
        let save_ci = saves_dir
            .as_deref()
            .map(crate::save_history::path_may_be_case_insensitive)
            .unwrap_or_else(|| gm.path.parent().is_some_and(crate::save_history::path_may_be_case_insensitive));
        let system_dirs: Vec<PathBuf> = crate::library::read_sources(&ctx.shared.es_systems)
            .into_iter()
            .filter(|(id, _)| id == own_sys)
            .map(|(_, dir)| dir)
            .collect();
        let in_system = |path: &Path| system_dirs.is_empty() || system_dirs.iter().any(|d| path.starts_with(d));
        let twins_for = |ci: bool| -> Vec<PathBuf> {
            let shown = sys.games.iter().filter(|other| sys.own_id(&other.path) == own_sys).map(|other| other.path.as_path());
            crate::frozen::twins_matching(&gm.path, shown, p.meta.hidden_games(), in_system, ci)
        };
        let shared = !twins_for(states_ci).is_empty();
        let shared_saves = if saves_dir.is_some() {
            !twins_for(save_ci).is_empty()
        } else {
            gm.path.parent().is_some_and(|dir| {
                twins_for(save_ci)
                    .into_iter()
                    .any(|other| other.parent().is_some_and(|od| crate::save_history::same_dir_following_links(od, dir)))
            })
        };
        let history = Some((crate::save_history::default_root(), crate::save_history::default_save_root()));
        let places = crate::game_files::Places { states: &ctx.roots.states, data: &ctx.shared.data_dir, protected: &[], shared, shared_saves, saves_dir, history };
        if let Ok(plan) = crate::game_files::plan(&sys.name, &gm.path, &places) {
            v["delete"] = json!({ "bytes": plan.game_bytes(), "files": plan.game.len(), "saves": plan.kept_bytes(), "saveFiles": plan.saves.len() + plan.states.len() + plan.history.len() });
        }
    }
    let shots = crate::screenshot::list(&ctx.roots.screenshots, &sys.name, &stem);
    v["shots"] = json!(shots.into_iter().take(SHOTS_MAX).map(|e| e.at).collect::<Vec<_>>());
    v["album"] = json!(super::media::game_album(ctx, &sys.name, &gm.path));
    v["albumOn"] = json!(crate::album::on(&ctx.shared.data_dir));
    let ix = ctx.shared.curator.lock().unwrap().index.clone();
    if let Some(ix) = ix {
        if let Some(at) = ix.find(&gm.path) {
            let versions = ix.versions(at);
            if versions.len() > 1 {
                let preferred = ix.preferred(at);
                let list: Vec<Value> = versions
                    .iter()
                    .map(|&j| {
                        let f = ix.game(j as usize);
                        json!({ "id": game_id(&f.path), "name": f.name, "system": f.system, "preferred": j as usize == preferred })
                    })
                    .collect();
                v["versions"] = json!(list);
                v["work"] = json!(ix.game(at).work);
            }
        }
    }
    Ok(Response::json(200, &v))
}

/// The pictures besides the box art that a query names (`kind=snap` or `title`); None for the box art itself.
fn picture_kind(q: Option<&str>) -> Result<Option<crate::game_pictures::Kind>, Response> {
    use crate::game_pictures::Kind;
    match q {
        None | Some("") | Some("box") => Ok(None),
        Some("snap") => Ok(Some(Kind::Snap)),
        Some("title") => Ok(Some(Kind::Title)),
        Some(_) => Err(Response::error(404, "No cover.")),
    }
}

/// `/api/cover?id=`: the box art; `&kind=snap` or `title`: the game running or its title screen (Settings > Games >
/// Extras > Game pictures, `game_pictures`), read the same way and 404 when the player chose box art only.
fn cover(ctx: &Ctx, req: &Request) -> Result<Response, Response> {
    let lib = ctx.library();
    let (s, g) = req.query("id").and_then(|id| lib.game(id)).ok_or_else(|| Response::error(404, "No cover."))?;
    let (system, rom) = (&lib.systems[s].name, &lib.systems[s].games[g].path);
    let kind = picture_kind(req.query("kind"))?;
    let custom = kind.is_none().then(|| crate::covers::custom::existing(&ctx.shared.data_dir, system, rom)).flatten();
    let is_custom = custom.is_some();
    let path = match kind {
        None => custom.unwrap_or_else(|| crate::covers::cover_path(&ctx.shared.data_dir, system, rom)),
        Some(_) if !crate::settings::game_pictures(&ctx.shared.data_dir) => return Err(Response::error(404, "No cover.")),
        Some(kind) => crate::game_pictures::path(&ctx.shared.data_dir, kind, system, rom),
    };
    // The size first (a huge file in the covers folder is never read into memory), and never through a link out of
    // the artwork's place: the data folder, or the card's folder Android's Artwork storage moved it to
    // (`media_place::dir`, where every picture path above starts).
    let media = crate::media_place::dir(&ctx.shared.data_dir);
    let root = if path.starts_with(&media) { media } else { ctx.shared.data_dir.clone() };
    let bytes = super::files::read_inside(&path, &root, COVER_MAX).ok_or_else(|| Response::error(404, "No cover."))?;
    if !bytes.starts_with(b"\x89PNG") {
        return Err(Response::error(404, "No cover."));
    }
    let r = Response::new(200, "image/png", bytes);
    // A second change can have the same file size and mtime on cards with coarse timestamps.
    Ok(if is_custom { r } else { r.with("Cache-Control", "private, max-age=86400") })
}

/// A screenshot of a game (`id`, and `at`: the time part of its name, `screenshot::Entry::at`), as the PNG it is. Read
/// only; `at` is checked to be exactly such a time, so nothing else on the card can be asked for.
fn shot(ctx: &Ctx, req: &Request) -> Result<Response, Response> {
    let none = || Response::error(404, "No screenshot.");
    let at = req.query("at").ok_or_else(none)?;
    let path = if req.query("shelf").is_some() {
        // A picture of the player's shelf: no game behind it.
        crate::screenshot::find(&ctx.roots.screenshots, crate::share_shelf::FOLDER, crate::share_shelf::NAME, at).ok_or_else(none)?
    } else if let Some(name) = req.query("poster").and_then(crate::gallery::year_poster_name) {
        // A poster of the year (`year_shelf`): no game behind it either.
        crate::screenshot::find(&ctx.roots.screenshots, crate::gallery::YEAR_FOLDER, name, at).ok_or_else(none)?
    } else {
        let lib = ctx.library();
        let (s, g) = req.query("id").and_then(|id| lib.game(id)).ok_or_else(none)?;
        let game = &lib.systems[s].games[g];
        let stem = game.path.file_stem().and_then(|s| s.to_str()).unwrap_or_default();
        crate::screenshot::find(&ctx.roots.screenshots, &lib.systems[s].name, stem, at).ok_or_else(none)?
    };
    // The size first, like the covers (a huge file in that folder is never read into memory), and never through a link
    // out of the screenshots folder.
    let bytes = super::files::read_inside(&path, &ctx.roots.screenshots, SHOT_MAX).filter(|b| b.starts_with(b"\x89PNG")).ok_or_else(none)?;
    // The name says when it was taken and never changes: the browser may keep it. A poster's name can come again (one
    // deleted, a clock set back): never kept.
    let cache = if req.query("poster").is_some() { "private, no-store" } else { "private, max-age=86400" };
    let mut resp = Response::new(200, "image/png", bytes).with("Cache-Control", cache);
    if req.query("download") == Some("1") {
        let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("screenshot.png");
        resp = resp.with("Content-Disposition", &super::media::attachment_header(fname));
    }
    Ok(resp)
}

fn stats(ctx: &Ctx) -> Response {
    let lib = ctx.library();
    let p = player(&ctx.shared.data_dir);
    let mut per_system: Vec<(u64, u32, usize)> = vec![(0, 0, 0); lib.systems.len()];
    let mut games: Vec<(u64, usize, usize)> = Vec::new();
    for (s, sys) in lib.systems.iter().enumerate() {
        for (g, game) in sys.games.iter().enumerate() {
            let m = p.meta.get(&game.path);
            let secs = m.secs.max(p.recents.get(&game.path).map_or(0, |r| r.1));
            if secs > 0 {
                per_system[s].0 += secs;
                per_system[s].1 += m.sessions;
                per_system[s].2 += 1;
                games.push((secs, s, g));
            }
        }
    }
    games.sort_by_key(|g| std::cmp::Reverse(g.0));
    let top: Vec<Value> = games.iter().take(30).map(|&(_, s, g)| row(ctx, &lib, &p, s, g)).collect();
    let mut systems: Vec<Value> = lib
        .systems
        .iter()
        .zip(&per_system)
        .filter(|(_, t)| t.0 > 0)
        .map(|(s, t)| json!({ "id": s.name, "name": s.fullname, "stripe": stripe(&s.name), "secs": t.0, "sessions": t.1, "played": t.2, "games": s.games.len() }))
        .collect();
    systems.sort_by_key(|v| std::cmp::Reverse(v["secs"].as_u64().unwrap_or(0)));
    let total: u64 = per_system.iter().map(|t| t.0).sum();
    let sessions: u32 = per_system.iter().map(|t| t.1).sum();
    let mut history = ctx.history.or_else(super::history_source).and_then(|f| f(&ctx.shared.data_dir));
    if let Some(h) = history.as_mut() {
        let private = [ctx.shared.data_dir.to_string_lossy().into_owned(), ctx.roots.roms.to_string_lossy().into_owned()];
        without_paths(h, &lib, &private);
    }
    Response::json(200, &json!({ "totalSecs": total, "sessions": sessions, "played": games.len(), "systems": systems, "games": top, "history": history }))
}

/// The play history as the browser gets it: no path leaves the Pocket. Every `path` field goes; a game that is in the
/// library gets its id instead (for a link to its page). Beyond that, whatever looks like a path goes too:
/// an entry whose key has a slash in it, and any text that starts with a slash, mentions `/storage/` or `roms/`,
/// or contains one of `private` (the data folder, the ROMs folder) becomes null.
pub fn without_paths(v: &mut Value, lib: &LibCache, private: &[String]) {
    match v {
        Value::Object(map) => {
            if let Some(p) = map.remove("path") {
                if let Some((path, &(s, g))) = p.as_str().map(Path::new).and_then(|p| lib.by_path.get(p).map(|at| (p, at))) {
                    map.insert("id".into(), json!(game_id(path)));
                    // The name the game list shows (two versions told apart), not the one the log was written with.
                    if let Some(game) = lib.systems.get(s).and_then(|s| s.games.get(g)).filter(|_| map.get("name").is_some_and(Value::is_string)) {
                        map.insert("name".into(), json!(game.name));
                    }
                }
            }
            map.retain(|k, _| !k.contains(['/', '\\']));
            for (_, x) in map.iter_mut() {
                without_paths(x, lib, private);
            }
        }
        Value::Array(list) => list.iter_mut().for_each(|x| without_paths(x, lib, private)),
        Value::String(s) if looks_like_path(s, private) => *v = Value::Null,
        _ => {}
    }
}

fn looks_like_path(s: &str, private: &[String]) -> bool {
    s.starts_with(['/', '\\']) || s.contains("/storage/") || s.contains("roms/") || s.contains("roms\\") || private.iter().any(|p| !p.is_empty() && s.contains(p.as_str()))
}

fn battery(ctx: &Ctx) -> Response {
    // The companion's own thread may read the file when the sampler hasn't yet (the UI never does).
    crate::battery_history::load_now(&ctx.shared.data_dir);
    let h = crate::battery_history::view();
    let now = crate::recents::now_secs();
    let samples: Vec<Value> = h.recent(now, crate::battery_history::KEEP).iter().map(|s| json!([s.t, s.capacity, s.charging as u8])).collect();
    let last = h.samples().last().map(|s| json!({ "t": s.t, "percent": s.capacity, "charging": s.charging, "full": s.full }));
    Response::json(200, &json!({ "now": now, "gap": crate::battery_history::GAP, "keep": crate::battery_history::KEEP, "last": last, "samples": samples }))
}

/// The screen, at most every [`SHOT_EVERY`] (the last one again in between), half size, as PNG.
fn screenshot(ctx: &Ctx) -> Response {
    // Settings and the first-start steps can show the pairing code, passwords and keys: never captured.
    let private = || ctx.shared.screen_private.load(Ordering::Relaxed);
    if private() {
        return hidden_screen();
    }
    let mut guard = ctx.shot.lock().unwrap();
    if let Some((at, png)) = guard.as_ref() {
        if at.elapsed() < SHOT_EVERY {
            let age = at.elapsed().as_secs().to_string();
            return Response::new(200, "image/png", png.to_vec()).with("X-Shot-Age", &age);
        }
    }
    let Some(img) = (ctx.screenshot)() else {
        return Response::error(503, "No screenshot: the screen could not be read.");
    };
    // Settings opened while the picture was taken: it is thrown away.
    if private() {
        return hidden_screen();
    }
    let Some(png) = shrink_png(&img) else {
        return Response::error(500, "No screenshot.");
    };
    let png = Arc::new(png);
    *guard = Some((Instant::now(), png.clone()));
    Response::new(200, "image/png", png.to_vec()).with("X-Shot-Age", "0")
}

/// What the screenshot shows while the Pocket shows something private: a plain grey picture, marked so the page says
/// why.
fn hidden_screen() -> Response {
    let img = crate::image::Image { w: 248, h: 216, px: vec![0x00_2a_2a_2e; 248 * 216] };
    let png = shrink_png(&img).unwrap_or_default();
    Response::new(200, "image/png", png).with("X-Screen-Hidden", "1").with("X-Shot-Age", "0")
}

/// The picture at half size (each output pixel the mean of two by two), as PNG.
pub fn shrink_png(img: &crate::image::Image) -> Option<Vec<u8>> {
    // A picture whose pixels don't match its size is refused, never indexed past its end (a panic ends pocket-ui).
    if img.w == 0 || img.h == 0 || img.px.len() != (img.w as usize) * (img.h as usize) {
        return None;
    }
    let (w, h) = ((img.w / 2).max(1), (img.h / 2).max(1));
    let mut rgb = Vec::with_capacity((w * h * 3) as usize);
    for y in 0..h {
        for x in 0..w {
            let mut acc = [0u32; 3];
            for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
                let (sx, sy) = ((x * 2 + dx).min(img.w - 1), (y * 2 + dy).min(img.h - 1));
                let p = img.px[(sy * img.w + sx) as usize];
                acc[0] += (p >> 16) & 0xff;
                acc[1] += (p >> 8) & 0xff;
                acc[2] += p & 0xff;
            }
            rgb.extend(acc.iter().map(|c| (c / 4) as u8));
        }
    }
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        enc.set_compression(png::Compression::Fast);
        let mut writer = enc.write_header().ok()?;
        writer.write_image_data(&rgb).ok()?;
    }
    Some(out)
}

// --- uploads ---------------------------------------------------------------------------------------------------

fn uploads(ctx: &Ctx) -> Response {
    let lib = ctx.library();
    // One folder per console sold under regional names (`library::upload_folders`): a Genesis file isn't asked about.
    let offered = library::upload_folders(lib.info.iter().filter(|s| files::system_folder_ok(&ctx.roots, s)));
    let systems: Vec<Value> = offered.iter().map(|s| json!({ "id": s.id, "name": s.name, "folder": s.folder, "extensions": s.extensions })).collect();
    // What a file type means where several systems take it (`.md` is the Mega Drive, not its hacks folder), as the phone's
    // upload page decides (`phone_upload::PREFER`); a console's other folder when it is the one offered (`genesis`).
    let prefer: std::collections::BTreeMap<String, String> = crate::phone_upload::prefer_map().into_iter()
        .map(|(ext, id)| { let id = offered.iter().find(|s| crate::region_pairs::same_shelf(&s.id, &id)).map_or(id, |s| s.id.clone()); (ext, id) })
        .collect();
    let bios: Vec<Value> = files::bios_report(&ctx.roots.bios)
        .into_iter()
        .map(|n| json!({ "label": n.label, "files": n.files, "found": n.found, "missing": n.missing_line() }))
        .collect();
    let ports = files::ports_needing_files(&ctx.roots);
    let patch_systems = super::patches::patchable_systems(&lib);
    let free = files::free_space(&ctx.roots.roms);
    Response::json(
        200,
        &json!({
            "systems": systems,
            "patchSystems": patch_systems,
            "prefer": prefer,
            "bios": bios,
            "ports": ports,
            "free": free,
            "reserve": files::RESERVE,
            "max": { "rom": files::MAX_ROM, "bios": files::MAX_BIOS, "port": files::MAX_PORT, "patch": files::MAX_PATCH },
        }),
    )
}

/// Where an upload described by the query goes, its limit, and for `kind=patch` its target base ROM.
fn target(ctx: &Ctx, req: &Request) -> Result<(PathBuf, u64, Option<(PathBuf, String)>), Refused> {
    let name = req.query("name").unwrap_or("");
    match req.query("kind") {
        Some("rom") => {
            let lib = ctx.library();
            let id = req.query("system").unwrap_or("");
            let offered = library::upload_folders(lib.info.iter().filter(|s| files::system_folder_ok(&ctx.roots, s)));
            let sys = offered.iter().find(|s| s.id == id).or_else(|| lib.info.iter().find(|s| s.id == id)).ok_or_else(|| Refused::NotAllowed("Choose a system for this file.".into()))?;
            Ok((files::rom_target(&ctx.roots, sys, name)?, files::MAX_ROM, None))
        }
        Some("bios") => Ok((files::bios_target(&ctx.roots, name, req.query("sub"))?, files::MAX_BIOS, None)),
        Some("port") => {
            let rel = req.query("rel").filter(|r| !r.is_empty()).unwrap_or(name);
            Ok((files::port_target(&ctx.roots, req.query("dir").unwrap_or(""), rel)?, files::MAX_PORT, None))
        }
        Some("patch") => {
            let lib = ctx.library();
            let id = req.query("game").unwrap_or("");
            let (s, g) = lib.game(id).ok_or_else(|| Refused::NotAllowed("Choose a game for this patch.".into()))?;
            let game = &lib.systems[s].games[g];
            let dst = files::patch_target(&ctx.roots, &game.path, name)?;
            Ok((dst, files::MAX_PATCH, Some((game.path.clone(), game.name.clone()))))
        }
        _ => Err(Refused::NotAllowed("Unknown kind of upload.".into())),
    }
}

/// The path as the player knows it: "roms/gba/Game.gba".
fn shown(ctx: &Ctx, path: &Path) -> String {
    let base = ctx.roots.roms.parent().unwrap_or(Path::new("/"));
    // Targets are written through the resolved folders (`files::inside`): the ROMs folder resolved, too.
    let real = ctx.roots.roms.canonicalize().ok().and_then(|r| r.parent().map(Path::to_path_buf));
    let rel = path.strip_prefix(base).ok().or_else(|| real.as_deref().and_then(|r| path.strip_prefix(r).ok()));
    rel.unwrap_or(path).to_string_lossy().into_owned()
}

fn upload_check(ctx: &Ctx, req: &Request) -> Response {
    let size: u64 = req.query("size").and_then(|s| s.parse().ok()).unwrap_or(0);
    match target(ctx, req).and_then(|(t, max, _)| files::fits(&t, size, max).map(|()| t)) {
        Ok(t) => Response::json(
            200,
            &json!({
                "ok": true,
                "name": t.file_name().map(|n| n.to_string_lossy().into_owned()),
                "path": shown(ctx, &t),
                "exists": std::fs::symlink_metadata(&t).is_ok(),
            }),
        ),
        Err(e) => Response::json(e.status(), &json!({ "ok": false, "error": e.message() })),
    }
}

/// Validates a completed temporary patch upload before renaming it into `target`: its structure, and with the game it
/// is for (`rom`) the whole patch applied to that game, so a patch for another revision never replaces one that works.
/// The game is read whole for that: a game started meanwhile wins and the upload is sent again afterwards.
fn validate_patch_tmp(ctx: &Ctx, target: &Path, tmp: &Path, rom: Option<&Path>) -> Result<(), Refused> {
    use crate::softpatch::Refusal;
    let fmt = crate::softpatch::Format::of(target).ok_or_else(|| Refused::NotAllowed("Only .ips, .bps and .ups patch files are supported.".into()))?;
    let bytes = std::fs::read(tmp).map_err(|_| Refused::Io("Could not read the uploaded patch.".into()))?;
    let checked = match rom {
        Some(_) if ctx.shared.playing() => {
            return Err(Refused::Io("A game started before the patch could be checked. Send it again after quitting the game.".into()));
        }
        Some(rom) => crate::softpatch::check_against_rom(rom, fmt, &bytes),
        None => crate::softpatch::inspect(fmt, &bytes).map(drop).map_err(Refusal::from),
    };
    checked.map_err(|e| match e {
        Refusal::TooBig => Refused::TooBig("This patch makes the game too big for pocket-core.".into()),
        Refusal::OtherVersion => Refused::Invalid("This patch is for another version of the game. The patch you had stays.".into()),
        Refusal::Damaged | Refusal::Kind => Refused::Invalid("This file is damaged or not a valid patch.".into()),
    })
}

fn progress(ctx: &Ctx, req: &Request, path: &Path, size: u64) -> super::transfer::Upload {
    let system = match req.query("kind") {
        Some("rom") => req.query("system").unwrap_or("").to_string(),
        Some("patch") => {
            let lib = ctx.library();
            lib.game(req.query("game").unwrap_or("")).map(|(s, _)| lib.systems[s].name.clone()).unwrap_or_default()
        }
        Some("bios") => "BIOS".into(),
        _ => "Ports".into(),
    };
    super::transfer::Upload::begin(&ctx.shared, path, &system, size)
}

fn upload(ctx: &Ctx, req: &Request, body: &mut impl BufRead) -> Response {
    let Some(len) = req.content_length else {
        return Response::error(411, "The browser did not say how large the file is.");
    };
    let overwrite = req.query("overwrite") == Some("1");
    let (t, max, patch_rom) = match target(ctx, req) {
        Ok(t) => t,
        Err(e) => return Response::json(e.status(), &json!({ "ok": false, "error": e.message() })),
    };
    // Room for it, held until it ends: uploads at the same time can't all take the same free space.
    let _room = match files::reserve(&t, len, max) {
        Ok(r) => r,
        Err(e) => return Response::json(e.status(), &json!({ "ok": false, "error": e.message() })),
    };
    let (wait, abort) = (|| ctx.shared.playing(), || ctx.stopped.load(Ordering::Relaxed));
    let is_patch = req.query("kind") == Some("patch");
    let gate = files::Gate { wait: &wait, abort: &abort, no_programs: req.query("kind") == Some("port") };
    let progress = progress(ctx, req, &t, len);
    let mut reader = progress.reader(body, 0);
    match files::receive_checked(&mut reader, &t, &ctx.roots.uploads, len, overwrite, &gate, |tmp| {
        if is_patch {
            validate_patch_tmp(ctx, &t, tmp, patch_rom.as_ref().map(|(rom, _)| rom.as_path()))?;
        }
        Ok(())
    }) {
        Ok(w) => {
            progress.saved();
            uploaded(ctx, req.query("kind").unwrap_or(""), &t, &w, patch_rom.as_ref())
        }
        Err(e) => Response::json(e.status(), &json!({ "ok": false, "error": e.message() })),
    }
}

/// The answer to a finished upload, whole or in pieces: where it went; the library read again for a game, the
/// system named for a BIOS file, and the patch activated for its base game.
fn uploaded(ctx: &Ctx, kind: &str, t: &Path, w: &files::Written, patch_rom: Option<&(PathBuf, String)>) -> Response {
    let mut v = json!({ "ok": true, "path": shown(ctx, t), "bytes": w.bytes, "replaced": w.replaced });
    if kind == "rom" {
        // Read here, on this low-priority thread: the App only swaps the list in (`app_web.rs`).
        ctx.stale.store(true, Ordering::Relaxed);
        let lib = ctx.library();
        let _ = ctx.shared.edit(Edit::LibraryChanged(super::Systems(Arc::new(lib.systems.clone()))));
    }
    if kind == "patch" {
        if let Some((rom, game_name)) = patch_rom {
            let entries = crate::softpatch::find_all(rom);
            let matched = entries.iter().find(|e| e.files.first().is_some_and(|p| p == t))
                .or_else(|| entries.iter().find(|e| e.files.first().and_then(|p| p.file_name()) == t.file_name()));
            if let Some(entry) = matched {
                crate::softpatch::set_selected_choice(&ctx.shared.data_dir, rom, Some(&entry.id));
                v["patch"] = json!(entry.label);
            }
            v["game"] = json!(game_name);
            ctx.stale.store(true, Ordering::Relaxed);
            let lib = ctx.library();
            let _ = ctx.shared.edit(Edit::LibraryChanged(super::Systems(Arc::new(lib.systems.clone()))));
        }
    }
    if kind == "bios" {
        let rel = t.strip_prefix(&ctx.roots.bios).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
        v["bios"] = json!(files::bios_for(&rel));
    }
    println!("web: uploaded {} ({} bytes)", shown(ctx, t), w.bytes);
    Response::json(200, &v)
}

fn refused(e: &Refused) -> Response {
    let mut v = json!({ "ok": false, "error": e.message() });
    if let Refused::Offset(at) = e {
        v["received"] = json!(at);
    }
    Response::json(e.status(), &v)
}

/// Starts an upload in pieces (`kind`, `name`, … as for `/api/upload`, `size` the whole file's bytes, fixed here):
/// every check of a whole upload, the room held, the temporary file made. Answers its `id` and the piece size.
/// Browsers send large files this way: Chrome on Android can't send a 1.6 GB file in one request (25.11.2026).
fn upload_start(ctx: &Ctx, req: &Request, who: &Principal) -> Response {
    let Some(size) = req.query("size").and_then(|s| s.parse::<u64>().ok()) else {
        return Response::error(411, "The browser did not say how large the file is.");
    };
    let overwrite = req.query("overwrite") == Some("1");
    let kind = req.query("kind").unwrap_or("").to_string();
    let (t, max, patch_rom) = match target(ctx, req) {
        Ok(t) => t,
        Err(e) => return refused(&e),
    };
    // A file the browser starts again replaces its own upload of it that was left: its room is free again.
    let owner = who.id();
    drop(ctx.pieces.sweep(|u: &PieceUpload| u.owner == owner && u.save.is_none() && u.part.target() == t));
    let room = match files::reserve(&t, size, max) {
        Ok(r) => r,
        Err(e) => return refused(&e),
    };
    let part = match files::Partial::begin(&t, &ctx.roots.uploads, size, overwrite, kind == "port", room) {
        Ok(p) => p,
        Err(e) => return refused(&e),
    };
    let progress = progress(ctx, req, &t, size);
    let id = ctx.pieces.add(PieceUpload { progress, part, kind, owner, save: None, patch_rom });
    println!("web: upload in pieces started ({size} bytes)");
    Response::json(200, &json!({ "ok": true, "id": id, "piece": files::PIECE, "path": shown(ctx, &t) }))
}

/// Starts putting a save or state back in pieces (`saves::begin_pieces`: the checks of `/api/saves/upload`); its
/// pieces go to `/api/upload/part` and `/api/upload/cancel` as a game file's do. Answers its `id` and the piece size.
fn saves_upload_start(ctx: &Ctx, req: &Request, who: &Principal) -> Response {
    let owner = who.id();
    let size = req.query("size").and_then(|s| s.parse::<u64>().ok()).unwrap_or(0);
    // The same file for the same place started again replaces the one this browser left: its room is free again.
    let stale = |t: &Path| drop(ctx.pieces.sweep(|u: &PieceUpload| u.owner == owner && u.save.as_ref().is_some_and(|s| s.target == t)));
    let (save, part) = match super::saves::begin_pieces(ctx, req, stale) {
        Ok(s) => s,
        Err(r) => return r,
    };
    let progress = super::transfer::Upload::begin(&ctx.shared, &save.target, &save.system, size);
    let id = ctx.pieces.add(PieceUpload { progress, part, kind: "save".into(), owner, save: Some(save), patch_rom: None });
    println!("web: putting a save back in pieces ({size} bytes)");
    Response::json(200, &json!({ "ok": true, "id": id, "piece": files::PIECE }))
}

/// One piece of an upload in pieces: `id`, `offset` (where it starts; must be exactly the bytes the Pocket has) and
/// the bytes as the body. The last one puts the file in place and answers as `/api/upload` does. A piece at the
/// wrong place is refused with the bytes the Pocket has (`received`), so the browser can go on from there.
fn upload_part(ctx: &Ctx, req: &Request, body: &mut impl BufRead, who: &Principal) -> Response {
    let Some(len) = req.content_length else {
        return Response::error(411, "The browser did not say how large the piece is.");
    };
    let id = req.query("id").unwrap_or("");
    let Some(offset) = req.query("offset").and_then(|s| s.parse::<u64>().ok()) else {
        return Response::error(400, "Where does this piece go?");
    };
    let gone = || Response::json(404, &json!({ "ok": false, "error": "That upload is not on the Pocket any more. Nothing was kept.", "gone": true }));
    let Some(slot) = ctx.pieces.get(id) else {
        files::discard(body, len);
        return gone();
    };
    let mut up = slot.lock().unwrap_or_else(|e| e.into_inner());
    if up.owner != who.id() {
        drop(up);
        files::discard(body, len);
        return gone();
    }
    // A game file's piece waits while a game runs; a save's ends the put-back (its saves are the game's now), also
    // when a game started and ended since its last piece (`saves::PieceSave::stopped`).
    let added = {
        let PieceUpload { part, save, progress, .. } = &mut *up;
        let save = save.as_ref();
        let (wait, abort) = (|| save.is_none() && ctx.shared.playing(), || ctx.stopped.load(Ordering::Relaxed) || save.is_some_and(|s| s.stopped(ctx)));
        let gate = files::Gate { wait: &wait, abort: &abort, no_programs: false };
        let result = part.append(&mut progress.reader(body, offset), offset, len, &gate);
        // A short piece is rolled back before the browser retries it.
        if matches!(result, Err(Refused::Short)) { progress.record(part.received()); }
        result
    };
    match added {
        Ok(()) if !up.part.complete() => Response::json(200, &json!({ "ok": true, "received": up.part.received() })),
        Ok(()) if up.save.is_some() => {
            ctx.pieces.remove(id);
            let PieceUpload { part, save, .. } = &mut *up;
            let done = super::saves::end_pieces(ctx, part, save.as_ref().unwrap());
            if done.status == 200 { up.progress.saved(); }
            drop(up);
            done
        }
        Ok(()) => {
            ctx.pieces.remove(id);
            let (kind, t, patch_rom) = (up.kind.clone(), up.part.target().to_path_buf(), up.patch_rom.clone());
            let is_patch = kind == "patch";
            let done = up.part.finish(|tmp| {
                if is_patch {
                    validate_patch_tmp(ctx, &t, tmp, patch_rom.as_ref().map(|(rom, _)| rom.as_path()))?;
                }
                Ok(())
            });
            if done.is_ok() { up.progress.saved(); }
            drop(up);
            match done {
                Ok(w) => uploaded(ctx, &kind, &t, &w, patch_rom.as_ref()),
                Err(e) => {
                    println!("web: upload in pieces refused at the end ({})", e.status());
                    refused(&e)
                }
            }
        }
        Err(e) if files::Partial::goes_on(&e) => {
            if matches!(e, Refused::Offset(_)) {
                files::discard(body, len);
            }
            let mut v = json!({ "ok": false, "error": e.message(), "received": up.part.received() });
            if matches!(e, Refused::Short) {
                v["error"] = json!("The piece was cut off. Send it again.");
            }
            Response::json(e.status(), &v)
        }
        Err(e) => {
            println!("web: upload in pieces stopped at {} of {} bytes ({})", up.part.received(), up.part.total(), e.status());
            let answer = match up.save.as_ref() {
                Some(save) => super::saves::stopped_piece(ctx, save, e),
                None => refused(&e),
            };
            drop(up);
            ctx.pieces.remove(id);
            answer
        }
    }
}

/// The page gave up on an upload in pieces: its temporary file goes, its room is free.
fn upload_cancel(ctx: &Ctx, req: &Request, who: &Principal) -> Response {
    let id = req.query("id").unwrap_or("");
    if let Some(slot) = ctx.pieces.get(id) {
        let mine = slot.lock().unwrap_or_else(|e| e.into_inner()).owner == who.id();
        drop(slot);
        if mine {
            ctx.pieces.remove(id);
            println!("web: upload in pieces cancelled");
        }
    }
    Response::json(200, &json!({ "ok": true }))
}

// --- edits -----------------------------------------------------------------------------------------------------

fn text_of(v: &Value, key: &str) -> String {
    v.get(key).and_then(|t| t.as_str()).unwrap_or_default().to_string()
}

fn edit(ctx: &Ctx, path: &str, req: &Request, body: &mut impl Read) -> Result<Response, Response> {
    let v = json_body(req, body)?;
    let lib = ctx.library();
    let game = || -> Result<(String, String, PathBuf), Response> {
        let (s, g) = v.get("id").and_then(|i| i.as_str()).and_then(|id| lib.game(id)).ok_or_else(|| Response::error(404, "That game is not on the Pocket any more."))?;
        let (sys, gm) = (&lib.systems[s], &lib.systems[s].games[g]);
        Ok((sys.name.clone(), gm.name.clone(), gm.path.clone()))
    };
    // Numbers that don't fit are refused, never cut down to another shelf's.
    let shelf = || v.get("index").and_then(|n| n.as_u64()).and_then(|n| usize::try_from(n).ok()).ok_or_else(|| Response::error(400, "Which shelf?"));
    let e = match path {
        "/api/game/favorite" => {
            let (system, name, path) = game()?;
            Edit::Favorite { system, name, path, on: v.get("on").and_then(|b| b.as_bool()).unwrap_or(true) }
        }
        "/api/game/status" => {
            let status = parse_status(&text_of(&v, "status")).ok_or_else(|| Response::error(400, "Unknown status."))?;
            Edit::Status { path: game()?.2, status }
        }
        "/api/game/note" => Edit::Note { path: game()?.2, note: text_of(&v, "note") },
        "/api/game/rating" => {
            // 0 takes the rating away; anything but 0 to 5 is refused, never cut down to another rating.
            let rating = v.get("rating").and_then(|n| n.as_u64()).filter(|n| *n <= crate::library_meta::RATING_MAX as u64).ok_or_else(|| Response::error(400, "A rating is 0 to 5."))?;
            Edit::Rating { path: game()?.2, rating: rating as u8 }
        }
        "/api/game/preferred" => {
            let path = game()?.2;
            let ix = ctx.shared.curator.lock().unwrap().index.clone().ok_or_else(|| Response::error(503, "Curator is still reading the library."))?;
            let work = ix.find(&path).and_then(|g| ix.game(g).work.clone()).ok_or_else(|| Response::error(409, "This game has no other versions."))?;
            Edit::Preferred { work, path }
        }
        "/api/game/delete" => {
            let (system, _, path) = game()?;
            Edit::DeleteGame { system, path, with_saves: v.get("saves").and_then(|b| b.as_bool()).unwrap_or(false) }
        }
        "/api/shelves/rename" => Edit::RenameShelf { index: shelf()?, was: text_of(&v, "was"), name: text_of(&v, "name") },
        "/api/shelves/delete" => Edit::DeleteShelf { index: shelf()?, was: text_of(&v, "was") },
        _ => return Err(Response::error(404, "Not found.")),
    };
    match ctx.shared.edit(e) {
        Ok(()) => Ok(Response::json(200, &json!({ "ok": true }))),
        Err(msg) => Err(Response::error(409, &msg)),
    }
}
