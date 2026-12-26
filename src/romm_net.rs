//! The requests of `romm`: one question, one answer ([`Net::call`]), and one file appended to its part ([`Net::fetch`]).
//!
//! * **Linux:** the system's curl, as the cover and update downloads. Its whole request (address, method, the token's
//!   header, the body) goes in through stdin as a curl config (`-K -`), so the token never shows in the process list.
//! * **Android:** Android's HTTPS for `https://` servers (`RommHttp.java`, the system's certificates), and a small HTTP/1.1
//!   client of our own ([`Plain`]) for a server at home under plain `http://`: the APK allows no clear-text traffic to
//!   Java's HTTP classes (`usesCleartextTraffic="false"`), and a RomM at home is usually `http://192.168.x.y:8080`.
//!
//! Every call has a time limit for connecting and one for a stalled transfer, and none runs on a UI or game thread.

use std::io::{BufRead, BufReader, Read, Write};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use crate::romm::{Failure, Fetched};

/// An answer: the HTTP status (0: none came) and the body. Without an answer the body names the reason when the way to
/// the server knows it ([`Answer::without`]); [`Answer::failure`] reads it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Answer {
    pub status: u16,
    pub body: Vec<u8>,
}

impl Answer {
    pub fn none() -> Answer {
        Answer::default()
    }

    /// No answer, and why. The status stays 0, so everything that waits for a server that is away goes on waiting.
    pub fn without(why: Failure) -> Answer {
        let body = REASONS.iter().find(|(_, f)| *f == why).map_or(&b""[..], |(name, _)| name.as_bytes());
        Answer { status: 0, body: body.to_vec() }
    }

    /// What went wrong (`None`: it worked).
    pub fn failure(&self) -> Option<Failure> {
        let known = REASONS.iter().find(|(name, _)| self.status == 0 && self.body == name.as_bytes());
        known.map(|(_, f)| f.clone()).or_else(|| Failure::of_status(self.status))
    }
}

/// The reasons for no answer that have words of their own. The names are also `RommHttp.java`'s (`ERR\n<name>`).
const REASONS: [(&str, Failure); 3] = [("tool", Failure::NoTool), ("name", Failure::UnknownName), ("certificate", Failure::Untrusted)];

/// The server's name wasn't found. Without a network no name is, and then the name isn't what is wrong.
pub fn name_not_found(online: bool) -> Failure {
    if online { Failure::UnknownName } else { Failure::Unreachable }
}

/// Whether there is a way out of this device now. Connecting a UDP socket only looks up the route: nothing is sent.
pub fn has_route() -> bool {
    use std::net::{Ipv4Addr, Ipv6Addr, UdpSocket};
    UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).and_then(|s| s.connect((Ipv4Addr::new(192, 0, 2, 1), 9))).is_ok()
        || UdpSocket::bind((Ipv6Addr::UNSPECIFIED, 0)).and_then(|s| s.connect((Ipv6Addr::new(0x2001, 0xdb8, 0, 0, 0, 0, 0, 1), 9))).is_ok()
}

/// The way to the server. `system` gives the platform's; tests answer from a list or a local server.
pub trait Net: Send + Sync {
    /// One request: `json` is sent as the body (a POST), `token` as `Authorization: Bearer`.
    fn call(&self, method: &str, url: &str, token: Option<&str>, json: Option<&str>) -> Answer;
    /// Whether the server's name in `url` can be found now: offline it can't, and nothing would be sent. Blocks for as long
    /// as the system looks for it.
    fn resolves(&self, url: &str) -> bool {
        let _ = url;
        true
    }
    /// Appends `url`'s bytes to `part` from its current length (a range request), calling `progress` with the part's
    /// length as it grows. `size`: what the whole file should be (0: unknown). Ends early when `stop` is set.
    fn fetch(&self, url: &str, token: &str, part: &Path, size: u64, stop: &AtomicBool, progress: &(dyn Fn(u64) + Sync)) -> Fetched;
    /// Sends the file at `file` as the form field `field` named `name` (`multipart/form-data`, a POST), `token` as
    /// `Authorization: Bearer`: how RomM takes a save (`romm_saves`). The answer as [`Net::call`]'s. A way to the server
    /// that can't send files (the pictures' sources) answers nothing.
    fn upload(&self, url: &str, token: &str, field: &str, name: &str, file: &Path) -> Answer {
        let _ = (url, token, field, name, file);
        Answer::none()
    }
    /// Sends a `multipart/form-data` POST with text `fields` (`(name, value)`) plus the file at `file` as form field
    /// `field` named `name`: how RomM 5.5+ takes a native snapshot push (`POST /api/snapshots`).
    fn upload_with_fields(&self, url: &str, token: &str, fields: &[(&str, &str)], field: &str, name: &str, file: &Path) -> Answer {
        if fields.is_empty() {
            return self.upload(url, token, field, name, file);
        }
        Answer::none()
    }
}

/// A file name as it goes into a form: what a header and curl's form syntax can carry (no quotes, `;`, `\\` or line
/// breaks); RomM keeps it only as the save's name.
pub fn form_name(name: &str) -> String {
    let n: String = name.chars().map(|c| if c.is_control() || matches!(c, '"' | ';' | '\\' | '/' | ',') { '_' } else { c }).collect();
    if n.trim().is_empty() { "save.srm".into() } else { n }
}

/// The multipart body of one file in the form field `field`: (the `Content-Type` value, the body).
pub fn multipart(field: &str, name: &str, bytes: &[u8]) -> (String, Vec<u8>) {
    multipart_with_fields(&[], field, name, bytes)
}

/// The multipart body of text `fields` followed by one file in `field`: (the `Content-Type` value, the body).
pub fn multipart_with_fields(fields: &[(&str, &str)], field: &str, name: &str, bytes: &[u8]) -> (String, Vec<u8>) {
    // The boundary must not occur in the bytes or text fields: a fixed word plus the bytes' own MD5 can't (the MD5
    // would have to contain itself), and the check below makes sure.
    let mut boundary = format!("pocket-ui-{}", crate::md5::hex(bytes));
    while bytes.windows(boundary.len()).any(|w| w == boundary.as_bytes())
        || fields.iter().any(|(k, v)| k.contains(&boundary) || v.contains(&boundary))
    {
        boundary.push('x');
    }
    let extra_len: usize = fields.iter().map(|(k, v)| k.len() + v.len() + 96).sum();
    let mut body = Vec::with_capacity(bytes.len() + extra_len + 256);
    for &(k, v) in fields {
        body.extend_from_slice(
            format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"\r\n\r\n{v}\r\n", form_name(k)).as_bytes(),
        );
    }
    body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{}\"; filename=\"{}\"\r\nContent-Type: application/octet-stream\r\n\r\n", form_name(field), form_name(name)).as_bytes());
    body.extend_from_slice(bytes);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    (format!("multipart/form-data; boundary={boundary}"), body)
}

#[cfg(not(target_os = "android"))]
pub const PLATFORM: &str = "linux";
#[cfg(target_os = "android")]
pub const PLATFORM: &str = "android";

pub fn version() -> &'static str {
    crate::update::shown_version()
}

pub fn user_agent() -> String {
    format!("pocket-ui/{} ({PLATFORM})", version())
}

/// The most a list answer may be (a server of 50 000 games with their descriptions stays well under it).
const MAX_ANSWER: u64 = 96 << 20;
const CONNECT: Duration = Duration::from_secs(8);
/// A call that takes longer is given up.
const CALL_TIME: Duration = Duration::from_secs(60);
/// A transfer that moves fewer than [`STALL_BYTES`] in this long is given up (and resumed on the next start).
const STALL: Duration = Duration::from_secs(45);
const STALL_BYTES: u64 = 1024;

/// The platform's way to the server.
pub fn system() -> Box<dyn Net> {
    #[cfg(target_os = "android")]
    return Box::new(AndroidNet { plain: Plain::new() });
    #[cfg(not(target_os = "android"))]
    Box::new(Curl::new())
}

// ---- curl (Linux) -------------------------------------------------------------------------------------------------

/// A value in a curl config file: in quotes, with `\` and `"` escaped and no line breaks.
fn quoted(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for c in s.chars() {
        match c {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

/// The config curl reads from stdin: where, how, and the token's header.
fn curl_config(method: &str, url: &str, token: Option<&str>, json: Option<&str>) -> String {
    let mut cfg = format!("url = {}\n", quoted(url));
    if method != "GET" {
        cfg.push_str(&format!("request = {}\n", quoted(method)));
    }
    if let Some(t) = token {
        cfg.push_str(&format!("header = {}\n", quoted(&format!("Authorization: Bearer {t}"))));
    }
    cfg.push_str("header = \"Accept: application/json\"\n");
    if let Some(body) = json {
        cfg.push_str("header = \"Content-Type: application/json\"\n");
        cfg.push_str(&format!("data-binary = {}\n", quoted(body)));
    }
    cfg
}

/// Splits curl's output into the body and the status that `-w "\n%{http_code}"` put on the last line.
fn split_status(out: &[u8]) -> (Vec<u8>, u16) {
    let cut = out.iter().rposition(|b| *b == b'\n');
    let (body, code) = match cut {
        Some(i) => (&out[..i], &out[i + 1..]),
        None => (&out[..0], out),
    };
    let code = std::str::from_utf8(code).ok().and_then(|s| s.trim().parse::<u16>().ok()).unwrap_or(0);
    (body.to_vec(), code)
}

pub struct Curl {
    pub user_agent: String,
    /// Where curl is looked for instead of this process's `PATH` (the tests').
    path: Option<std::ffi::OsString>,
    online: fn() -> bool,
}

impl Curl {
    pub fn new() -> Curl {
        Curl { user_agent: user_agent(), path: None, online: has_route }
    }

    /// Only the curl in `path`, with or without a network around it.
    #[cfg(test)]
    pub(crate) fn found_in(path: &Path, online: bool) -> Curl {
        Curl { path: Some(path.into()), online: if online { || true } else { || false }, ..Curl::new() }
    }

    fn command(&self) -> std::process::Command {
        let mut cmd = std::process::Command::new("curl");
        // First, or curl reads the home folder's `.curlrc`: it could switch the certificate check off or write the
        // token into a trace.
        cmd.arg("-q").arg("-sS").arg("--connect-timeout").arg(CONNECT.as_secs().to_string()).arg("-A").arg(&self.user_agent);
        if let Some(path) = &self.path {
            cmd.env("PATH", path);
        }
        cmd
    }

    /// Why curl couldn't be started.
    fn not_started(e: &std::io::Error) -> Failure {
        if e.kind() == std::io::ErrorKind::NotFound { Failure::NoTool } else { Failure::Unreachable }
    }

    /// The exit codes of curl that say why there was no answer.
    fn reason(&self, code: Option<i32>) -> Option<Failure> {
        match code? {
            6 => Some(name_not_found((self.online)())),
            60 => Some(Failure::Untrusted),
            _ => None,
        }
    }

    /// Runs one request with `config` on stdin.
    fn ask(&self, mut cmd: std::process::Command, config: &str) -> Answer {
        use std::process::Stdio;
        cmd.args(["-w", "\n%{http_code}", "-K", "-"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(e) => return Answer::without(Self::not_started(&e)),
        };
        if let Some(mut stdin) = child.stdin.take() {
            let _ = stdin.write_all(config.as_bytes());
        }
        let Ok(out) = child.wait_with_output() else { return Answer::none() };
        if let Some(why) = self.reason(out.status.code()) {
            return Answer::without(why);
        }
        let (body, status) = split_status(&out.stdout);
        if !out.status.success() || status == 0 {
            return Answer::none();
        }
        Answer { status, body }
    }
}

impl Default for Curl {
    fn default() -> Self {
        Curl::new()
    }
}

/// The system's look-up of the server's name in `url` ([`Net::resolves`]).
fn name_resolves(url: &str) -> bool {
    use std::net::ToSocketAddrs;
    let rest = url.split_once("://").map_or(url, |(_, rest)| rest);
    let server = rest.split(['/', '?', '#']).next().unwrap_or_default();
    let server = server.rsplit_once('@').map_or(server, |(_, s)| s);
    let found = if server.contains(':') { server.to_socket_addrs() } else { (server, 443).to_socket_addrs() };
    found.is_ok_and(|mut addresses| addresses.next().is_some())
}

impl Net for Curl {
    fn resolves(&self, url: &str) -> bool {
        name_resolves(url)
    }

    fn call(&self, method: &str, url: &str, token: Option<&str>, json: Option<&str>) -> Answer {
        let mut cmd = self.command();
        cmd.args(["-L", "--max-redirs", "4", "--max-time"])
            .arg(CALL_TIME.as_secs().to_string())
            .arg("--max-filesize")
            .arg(MAX_ANSWER.to_string());
        self.ask(cmd, &curl_config(method, url, token, json))
    }

    fn upload(&self, url: &str, token: &str, field: &str, name: &str, file: &Path) -> Answer {
        self.upload_with_fields(url, token, &[], field, name, file)
    }

    fn upload_with_fields(&self, url: &str, token: &str, fields: &[(&str, &str)], field: &str, name: &str, file: &Path) -> Answer {
        let Some(cfg) = Self::upload_config(url, token, fields, field, name, file) else { return Answer::none() };
        let mut cmd = self.command();
        // No redirects: curl would send the save on to another host too (the plain and Android ways follow a 307/308
        // within the same host only).
        cmd.arg("--max-time").arg(CALL_TIME.as_secs().to_string()).arg("--max-filesize").arg(MAX_ANSWER.to_string());
        self.ask(cmd, &cfg)
    }

    fn fetch(&self, url: &str, token: &str, part: &Path, size: u64, stop: &AtomicBool, progress: &(dyn Fn(u64) + Sync)) -> Fetched {
        use std::process::Stdio;
        let len = |p: &Path| std::fs::metadata(p).map_or(0, |m| m.len());
        let mut cmd = self.command();
        cmd.args(["-f", "-L", "--max-redirs", "4"])
            .args(["--speed-limit", &STALL_BYTES.to_string(), "--speed-time", &STALL.as_secs().to_string()])
            .args(["-w", "%{http_code}"]);
        if size > 0 {
            cmd.arg("--max-filesize").arg(size.to_string());
        }
        if len(part) > 0 {
            cmd.args(["-C", "-"]);
        }
        cmd.arg("-o").arg(part).args(["-K", "-"]).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
        let mut child = match cmd.spawn() {
            Ok(child) => child,
            Err(e) => return Fetched::without(Self::not_started(&e)),
        };
        if let Some(mut stdin) = child.stdin.take() {
            // No token (ScreenScraper's pictures, `screenscraper`): no Authorization header at all.
            let _ = stdin.write_all(curl_config("GET", url, Some(token).filter(|t| !t.is_empty()), None).as_bytes());
        }
        let mut stdout = child.stdout.take();
        loop {
            progress(len(part));
            match child.try_wait() {
                Ok(Some(status)) => {
                    let mut out = Vec::new();
                    if let Some(s) = stdout.as_mut() {
                        let _ = s.read_to_end(&mut out);
                    }
                    let code = std::str::from_utf8(&out).ok().and_then(|s| s.trim().parse::<u16>().ok()).unwrap_or(0);
                    progress(len(part));
                    if let Some(why) = self.reason(status.code()) {
                        return Fetched::without(why);
                    }
                    return match status.code() {
                        Some(0) if matches!(code, 200 | 206) => Fetched::Done,
                        Some(0) => Fetched::Status(code),
                        Some(22) => Fetched::Status(code),
                        Some(7) => Fetched::Unreachable,
                        Some(28) if len(part) == 0 && code == 0 => Fetched::Unreachable,
                        Some(23) => write_failure(part),
                        // The server can't go on from the middle (no ranges): the next try starts the file anew.
                        Some(33) => {
                            let _ = std::fs::remove_file(part);
                            Fetched::Broke
                        }
                        // 63: bigger than RomM said; the size check after says so.
                        Some(63) => Fetched::Done,
                        _ => Fetched::Broke,
                    };
                }
                Ok(None) if stop.load(Ordering::Relaxed) => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return Fetched::Stopped;
                }
                Ok(None) => std::thread::sleep(Duration::from_millis(200)),
                Err(_) => return Fetched::Broke,
            }
        }
    }
}

impl Curl {
    fn upload_config(url: &str, token: &str, fields: &[(&str, &str)], field: &str, name: &str, file: &Path) -> Option<String> {
        let path = file.to_str()?;
        // curl's form syntax: `field=@path;filename=name`; a path with `;` or `"` can't be said in it (ours never has one).
        if path.contains([';', '"', '\n', '\r']) {
            return None;
        }
        let mut cfg = curl_config("POST", url, Some(token).filter(|t| !t.is_empty()), None);
        for &(k, v) in fields {
            if v.contains('\0') {
                return None;
            }
            cfg.push_str(&format!("form-string = {}\n", quoted(&format!("{}={v}", form_name(k)))));
        }
        // The path and name in quotes: a `,` or `;` in them is theirs, not curl's form syntax.
        cfg.push_str(&format!("form = {}\n", quoted(&format!("{}=@\"{path}\";filename=\"{}\"", form_name(field), form_name(name)))));
        Some(cfg)
    }
}

/// A write that failed: full (or as good as), or refused.
fn write_failure(part: &Path) -> Fetched {
    let dir = part.parent().unwrap_or(part);
    match crate::storage_space::free_space(dir) {
        Some((free, _)) if free < 4 << 20 => Fetched::NoSpace,
        _ => Fetched::CantWrite,
    }
}

// ---- plain HTTP (Android at home, and the tests) ------------------------------------------------------------------

/// `http://host:port/path?query` taken apart; None for anything else.
fn split_http(url: &str) -> Option<(String, u16, String)> {
    let rest = url.strip_prefix("http://")?;
    let (hostport, path) = match rest.find(['/', '?']) {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, "/"),
    };
    let path = if path.starts_with('?') { format!("/{path}") } else { path.to_string() };
    let (host, port) = if let Some(h) = hostport.strip_prefix('[') {
        let (h, after) = h.split_once(']')?;
        (h.to_string(), after.strip_prefix(':').map_or(Some(80), |p| p.parse().ok())?)
    } else {
        match hostport.rsplit_once(':') {
            Some((h, p)) => (h.to_string(), p.parse().ok()?),
            None => (hostport.to_string(), 80),
        }
    };
    (!host.is_empty() && !host.contains('@')).then_some((host, port, path))
}

/// The head of an answer: status and the headers we look at.
struct Head {
    status: u16,
    length: Option<u64>,
    chunked: bool,
    location: Option<String>,
    range_start: Option<u64>,
}

/// A host whose name has no address.
#[derive(Debug)]
struct NameNotFound(std::io::Error);

impl std::fmt::Display for NameNotFound {
    fn fmt(&self, f: &mut std::fmt::Formatter) -> std::fmt::Result {
        write!(f, "name not found: {}", self.0)
    }
}

impl std::error::Error for NameNotFound {}

fn is_unknown_name(e: &std::io::Error) -> bool {
    e.get_ref().is_some_and(|e| e.is::<NameNotFound>())
}

/// Why [`Plain`] got no answer.
fn plain_reason(e: &std::io::Error, online: fn() -> bool) -> Failure {
    if is_unknown_name(e) { name_not_found(online()) } else { Failure::Unreachable }
}

/// A small HTTP/1.1 client: one connection per request (`Connection: close`), lengths and chunked bodies, redirects
/// within plain HTTP. Only `http://`; nothing else is ever sent by it.
pub struct Plain {
    pub user_agent: String,
}

impl Plain {
    pub fn new() -> Plain {
        Plain { user_agent: user_agent() }
    }

    fn connect(host: &str, port: u16) -> std::io::Result<std::net::TcpStream> {
        use std::net::ToSocketAddrs;
        let mut last = std::io::Error::new(std::io::ErrorKind::NotFound, "no address");
        for addr in (host, port).to_socket_addrs().map_err(|e| std::io::Error::other(NameNotFound(e)))? {
            match std::net::TcpStream::connect_timeout(&addr, CONNECT) {
                Ok(s) => {
                    s.set_read_timeout(Some(STALL))?;
                    s.set_write_timeout(Some(STALL))?;
                    return Ok(s);
                }
                Err(e) => last = e,
            }
        }
        Err(last)
    }

    /// Sends one request and reads the head; the body is left in the reader.
    fn send(&self, method: &str, url: &str, token: Option<&str>, json: Option<&str>, from: u64) -> std::io::Result<(Head, BufReader<std::net::TcpStream>)> {
        let bad = || std::io::Error::new(std::io::ErrorKind::InvalidInput, "not an http address");
        let (host, port, path) = split_http(url).ok_or_else(bad)?;
        if path.contains(['\r', '\n', ' ']) || method.contains(['\r', '\n', ' ']) {
            return Err(bad());
        }
        let mut stream = Self::connect(&host, port)?;
        let host_header = if host.contains(':') { format!("[{host}]") } else { host.clone() };
        let host_header = if port == 80 { host_header } else { format!("{host_header}:{port}") };
        let mut req = format!("{method} {path} HTTP/1.1\r\nHost: {host_header}\r\nUser-Agent: {}\r\nAccept: application/json\r\nAccept-Encoding: identity\r\nConnection: close\r\n", self.user_agent);
        if let Some(t) = token.filter(|t| !t.is_empty() && t.chars().all(|c| c.is_ascii_graphic())) {
            req.push_str(&format!("Authorization: Bearer {t}\r\n"));
        }
        if from > 0 {
            req.push_str(&format!("Range: bytes={from}-\r\n"));
        }
        match json {
            Some(body) => req.push_str(&format!("Content-Type: application/json\r\nContent-Length: {}\r\n\r\n{body}", body.len())),
            None if method != "GET" => req.push_str("Content-Length: 0\r\n\r\n"),
            None => req.push_str("\r\n"),
        }
        stream.write_all(req.as_bytes())?;
        let mut reader = BufReader::new(stream);
        let head = read_head(&mut reader)?;
        Ok((head, reader))
    }

    /// One POST of a multipart body; a 307/308 within the same plain-HTTP host is followed (the same POST again), as a
    /// proxy in front of RomM may answer.
    fn post_form(&self, url: &str, token: &str, content_type: &str, body: &[u8]) -> std::io::Result<Answer> {
        let mut url = url.to_string();
        for _ in 0..4 {
            let (a, location) = self.post_form_once(&url, token, content_type, body)?;
            match location.filter(|_| matches!(a.status, 307 | 308)).and_then(|l| join_location(&url, &l)) {
                Some(n) if n.starts_with("http://") && same_host(&url, &n) => url = n,
                _ => return Ok(a),
            }
        }
        self.post_form_once(&url, token, content_type, body).map(|(a, _)| a)
    }

    fn post_form_once(&self, url: &str, token: &str, content_type: &str, body: &[u8]) -> std::io::Result<(Answer, Option<String>)> {
        let bad = || std::io::Error::new(std::io::ErrorKind::InvalidInput, "not an http address");
        let (host, port, path) = split_http(url).ok_or_else(bad)?;
        if path.contains(['\r', '\n', ' ']) || content_type.contains(['\r', '\n']) {
            return Err(bad());
        }
        let mut stream = Self::connect(&host, port)?;
        let host_header = if host.contains(':') { format!("[{host}]") } else { host.clone() };
        let host_header = if port == 80 { host_header } else { format!("{host_header}:{port}") };
        let mut req = format!("POST {path} HTTP/1.1\r\nHost: {host_header}\r\nUser-Agent: {}\r\nAccept: application/json\r\nAccept-Encoding: identity\r\nConnection: close\r\n", self.user_agent);
        if !token.is_empty() && token.chars().all(|c| c.is_ascii_graphic()) {
            req.push_str(&format!("Authorization: Bearer {token}\r\n"));
        }
        req.push_str(&format!("Content-Type: {content_type}\r\nContent-Length: {}\r\n\r\n", body.len()));
        stream.write_all(req.as_bytes())?;
        stream.write_all(body)?;
        let mut reader = BufReader::new(stream);
        let head = read_head(&mut reader)?;
        let started = Instant::now();
        let mut answer = Vec::new();
        let read = copy_body(&head, &mut reader, &mut answer, MAX_ANSWER, &mut |_| started.elapsed() < CALL_TIME);
        // A refusal (409) whose body broke off is still a refusal; only a success needs its whole answer.
        if read.is_err() && (200..300).contains(&head.status) {
            return Err(read.unwrap_err());
        }
        Ok((Answer { status: head.status, body: answer }, head.location))
    }

    /// [`send`] with up to 4 redirects inside plain HTTP (a redirect elsewhere is the answer).
    fn send_following(&self, method: &str, url: &str, token: Option<&str>, json: Option<&str>, from: u64) -> std::io::Result<(Head, BufReader<std::net::TcpStream>)> {
        let mut url = url.to_string();
        let mut method = method.to_string();
        let mut json = json.map(str::to_string);
        for _ in 0..4 {
            let (head, reader) = self.send(&method, &url, token, json.as_deref(), from)?;
            let next = head.location.as_deref().filter(|_| matches!(head.status, 301 | 302 | 303 | 307 | 308)).and_then(|l| join_location(&url, l));
            match next {
                Some(n) if n.starts_with("http://") && same_host(&url, &n) => {
                    if matches!(head.status, 301..=303) {
                        method = "GET".into();
                        json = None;
                    }
                    url = n;
                }
                _ => return Ok((head, reader)),
            }
        }
        self.send(&method, &url, token, json.as_deref(), from)
    }
}

impl Default for Plain {
    fn default() -> Self {
        Plain::new()
    }
}

/// The token only ever goes back to the host it was given for.
fn same_host(a: &str, b: &str) -> bool {
    match (split_http(a), split_http(b)) {
        (Some((h1, p1, _)), Some((h2, p2, _))) => h1.eq_ignore_ascii_case(&h2) && p1 == p2,
        _ => false,
    }
}

/// A `Location` against the address it came from.
fn join_location(base: &str, location: &str) -> Option<String> {
    if location.starts_with("http://") || location.starts_with("https://") {
        return Some(location.to_string());
    }
    let (host, port, _) = split_http(base)?;
    let host = if host.contains(':') { format!("[{host}]") } else { host };
    location.starts_with('/').then(|| format!("http://{host}:{port}{location}"))
}

fn read_head(r: &mut impl BufRead) -> std::io::Result<Head> {
    let bad = |m: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, m.to_string());
    let mut line = String::new();
    let mut total = 0usize;
    let mut next = |r: &mut dyn BufRead, line: &mut String| -> std::io::Result<()> {
        line.clear();
        let n = r.take(8192).read_line(line)?;
        total += n;
        if n == 0 || total > 64 * 1024 {
            return Err(bad("head"));
        }
        Ok(())
    };
    next(r, &mut line)?;
    let status = line.split_whitespace().nth(1).and_then(|s| s.parse::<u16>().ok()).filter(|_| line.starts_with("HTTP/1.")).ok_or_else(|| bad("status line"))?;
    let mut head = Head { status, length: None, chunked: false, location: None, range_start: None };
    loop {
        next(r, &mut line)?;
        let l = line.trim_end_matches(['\r', '\n']);
        if l.is_empty() {
            break;
        }
        let Some((k, v)) = l.split_once(':') else { continue };
        let (k, v) = (k.trim().to_ascii_lowercase(), v.trim());
        match k.as_str() {
            "content-length" => head.length = v.parse().ok(),
            "transfer-encoding" => head.chunked = v.to_ascii_lowercase().contains("chunked"),
            "location" => head.location = Some(v.to_string()),
            "content-range" => head.range_start = v.strip_prefix("bytes ").and_then(|r| r.split('-').next()).and_then(|s| s.trim().parse().ok()),
            _ => {}
        }
    }
    Ok(head)
}

/// Copies the body of `head` from `r` into `out`, at most `max` bytes; calls `each` after every piece.
fn copy_body(head: &Head, r: &mut impl BufRead, out: &mut dyn Write, max: u64, each: &mut dyn FnMut(u64) -> bool) -> std::io::Result<u64> {
    let too_big = || std::io::Error::new(std::io::ErrorKind::InvalidData, "too big");
    let stopped = || std::io::Error::new(std::io::ErrorKind::Interrupted, "stopped");
    let mut buf = vec![0u8; 64 * 1024];
    let mut done = 0u64;
    let mut copy = |r: &mut dyn Read, mut left: Option<u64>, done: &mut u64| -> std::io::Result<()> {
        loop {
            let want = left.map_or(buf.len(), |l| (l as usize).min(buf.len()));
            if want == 0 {
                return Ok(());
            }
            let n = r.read(&mut buf[..want])?;
            if n == 0 {
                return if left.is_some() { Err(std::io::ErrorKind::UnexpectedEof.into()) } else { Ok(()) };
            }
            *done += n as u64;
            if *done > max {
                return Err(too_big());
            }
            out.write_all(&buf[..n])?;
            if let Some(l) = left.as_mut() {
                *l -= n as u64;
            }
            if !each(*done) {
                return Err(stopped());
            }
        }
    };
    if head.chunked {
        loop {
            let mut size_line = String::new();
            r.take(1024).read_line(&mut size_line)?;
            let size = u64::from_str_radix(size_line.trim().split(';').next().unwrap_or("").trim(), 16).map_err(|_| std::io::Error::new(std::io::ErrorKind::InvalidData, "chunk"))?;
            if size == 0 {
                let mut rest = String::new();
                let _ = r.take(1024).read_line(&mut rest);
                return Ok(done);
            }
            copy(r, Some(size), &mut done)?;
            let mut crlf = [0u8; 2];
            r.read_exact(&mut crlf)?;
        }
    }
    copy(r, head.length, &mut done)?;
    Ok(done)
}

impl Net for Plain {
    fn call(&self, method: &str, url: &str, token: Option<&str>, json: Option<&str>) -> Answer {
        let started = Instant::now();
        let (head, mut r) = match self.send_following(method, url, token, json, 0) {
            Ok(x) => x,
            Err(e) => return Answer::without(plain_reason(&e, has_route)),
        };
        let mut body = Vec::new();
        let ok = copy_body(&head, &mut r, &mut body, MAX_ANSWER, &mut |_| started.elapsed() < CALL_TIME).is_ok();
        if !ok && (200..300).contains(&head.status) {
            return Answer::none();
        }
        Answer { status: head.status, body }
    }

    fn upload(&self, url: &str, token: &str, field: &str, name: &str, file: &Path) -> Answer {
        self.upload_with_fields(url, token, &[], field, name, file)
    }

    fn upload_with_fields(&self, url: &str, token: &str, fields: &[(&str, &str)], field: &str, name: &str, file: &Path) -> Answer {
        let Ok(bytes) = std::fs::read(file) else { return Answer::none() };
        let (content_type, body) = multipart_with_fields(fields, field, name, &bytes);
        self.post_form(url, token, &content_type, &body).unwrap_or_else(|e| Answer::without(plain_reason(&e, has_route)))
    }

    fn fetch(&self, url: &str, token: &str, part: &Path, size: u64, stop: &AtomicBool, progress: &(dyn Fn(u64) + Sync)) -> Fetched {
        let have = std::fs::metadata(part).map_or(0, |m| m.len());
        progress(have);
        let (head, mut r) = match self.send_following("GET", url, Some(token), None, have) {
            Ok(x) => x,
            Err(e) if matches!(e.kind(), std::io::ErrorKind::InvalidInput) => return Fetched::Unreachable,
            // A name without an address says more than "it broke", also when there is a part to go on from.
            Err(e) if have == 0 || is_unknown_name(&e) => return Fetched::without(plain_reason(&e, has_route)),
            Err(_) => return Fetched::Broke,
        };
        let append = head.status == 206 && head.range_start == Some(have) && have > 0;
        if head.status != 200 && !append {
            return Fetched::Status(head.status);
        }
        // A server that sent the whole file again: the part starts over.
        let file = std::fs::OpenOptions::new().create(true).write(true).append(append).truncate(!append).open(part);
        let Ok(mut file) = file else { return Fetched::CantWrite };
        let base = if append { have } else { 0 };
        let max = if size > 0 { size.saturating_sub(base) } else { u64::MAX };
        let mut moved_at = (Instant::now(), 0u64);
        let result = copy_body(&head, &mut r, &mut file, max, &mut |n| {
            progress(base + n);
            if n - moved_at.1 >= STALL_BYTES {
                moved_at = (Instant::now(), n);
            }
            !stop.load(Ordering::Relaxed) && moved_at.0.elapsed() < STALL
        });
        let _ = file.sync_all();
        match result {
            Ok(_) => Fetched::Done,
            Err(e) if e.kind() == std::io::ErrorKind::Interrupted && stop.load(Ordering::Relaxed) => Fetched::Stopped,
            Err(e) if e.raw_os_error() == Some(libc::ENOSPC) => Fetched::NoSpace,
            Err(e) if e.raw_os_error().is_some_and(|c| c == libc::EROFS || c == libc::EACCES) => Fetched::CantWrite,
            Err(_) => Fetched::Broke,
        }
    }
}

// ---- Android ------------------------------------------------------------------------------------------------------

/// The reason in the Activity's `ERR\n<why>`.
fn bridge_reason(reply: &str, online: fn() -> bool) -> Failure {
    match reply.strip_prefix("ERR\n").and_then(|why| REASONS.iter().find(|(name, _)| *name == why)) {
        Some((_, Failure::UnknownName)) => name_not_found(online()),
        Some((_, why)) => why.clone(),
        None => Failure::Unreachable,
    }
}

/// What the Activity answers: `OK\n<status>\n<body>`, or `ERR\n<why>` when nothing came back.
pub fn parse_bridge(reply: &str) -> Answer {
    let Some(rest) = reply.strip_prefix("OK\n") else { return Answer::without(bridge_reason(reply, has_route)) };
    let (status, body) = rest.split_once('\n').unwrap_or((rest, ""));
    match status.trim().parse::<u16>() {
        Ok(status) if status > 0 => Answer { status, body: body.as_bytes().to_vec() },
        _ => Answer::none(),
    }
}

/// The screen kept on while a RomM game downloads (`PocketBase.awakeHold`): on when made, off when dropped.
#[cfg(target_os = "android")]
struct AwakeHold(bool);

#[cfg(target_os = "android")]
impl AwakeHold {
    fn new() -> Self {
        AwakeHold(crate::platform::android::strings("awakeHold", &["on"]).is_ok())
    }
}

#[cfg(target_os = "android")]
impl Drop for AwakeHold {
    fn drop(&mut self) {
        if self.0 {
            let _ = crate::platform::android::strings("awakeHold", &["off"]);
        }
    }
}

/// Encodes extra multipart text fields as UTF-8 byte-length-framed records (`<klen>:<vlen>\n<k><v>`) for the Android
/// HTTPS bridge (`RommHttp.uploadFields`).
#[cfg(any(target_os = "android", test))]
fn encode_upload_fields(fields: &[(&str, &str)]) -> String {
    let mut out = String::new();
    for &(k, v) in fields {
        let k = form_name(k);
        out.push_str(&format!("{}:{}\n{k}{v}", k.len(), v.len()));
    }
    out
}

/// Android: `https://` through the Activity (`RommHttp.java`), plain `http://` through [`Plain`].
#[cfg(target_os = "android")]
pub struct AndroidNet {
    pub plain: Plain,
}

#[cfg(target_os = "android")]
impl Net for AndroidNet {
    fn resolves(&self, url: &str) -> bool {
        name_resolves(url)
    }

    fn call(&self, method: &str, url: &str, token: Option<&str>, json: Option<&str>) -> Answer {
        if url.starts_with("http://") {
            return self.plain.call(method, url, token, json);
        }
        match crate::platform::android::strings("rommRequest", &[method, url, token.unwrap_or(""), json.unwrap_or(""), &self.plain.user_agent]) {
            Ok(reply) => parse_bridge(&reply),
            Err(_) => Answer::none(),
        }
    }

    fn upload(&self, url: &str, token: &str, field: &str, name: &str, file: &Path) -> Answer {
        if url.starts_with("http://") {
            return self.plain.upload(url, token, field, name, file);
        }
        let Some(path) = file.to_str() else { return Answer::none() };
        match crate::platform::android::strings("rommUpload", &[url, token, path, &form_name(field), &form_name(name), &self.plain.user_agent]) {
            Ok(reply) => parse_bridge(&reply),
            Err(_) => Answer::none(),
        }
    }

    fn upload_with_fields(&self, url: &str, token: &str, fields: &[(&str, &str)], field: &str, name: &str, file: &Path) -> Answer {
        if url.starts_with("http://") {
            return self.plain.upload_with_fields(url, token, fields, field, name, file);
        }
        if fields.is_empty() {
            return self.upload(url, token, field, name, file);
        }
        let Some(path) = file.to_str() else { return Answer::none() };
        let encoded = encode_upload_fields(fields);
        match crate::platform::android::strings("rommUploadFields", &[url, token, &encoded, path, &form_name(field), &form_name(name), &self.plain.user_agent]) {
            Ok(reply) => parse_bridge(&reply),
            Err(_) => Answer::none(),
        }
    }

    fn fetch(&self, url: &str, token: &str, part: &Path, size: u64, stop: &AtomicBool, progress: &(dyn Fn(u64) + Sync)) -> Fetched {
        // The screen stays on for the whole download, https or a LAN server's plain http (`Awake.java`), off again however it ends.
        let _awake = AwakeHold::new();
        if url.starts_with("http://") {
            return self.plain.fetch(url, token, part, size, stop, progress);
        }
        let Some(part_str) = part.to_str() else { return Fetched::CantWrite };
        // Java looks for this file between two pieces: it is how B stops it.
        let stop_file = part.with_extension("stop");
        let _ = std::fs::remove_file(&stop_file);
        let done = AtomicBool::new(false);
        let reply = std::thread::scope(|s| {
            s.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    progress(std::fs::metadata(part).map_or(0, |m| m.len()));
                    if stop.load(Ordering::Relaxed) {
                        let _ = std::fs::write(&stop_file, b"");
                    }
                    std::thread::sleep(Duration::from_millis(200));
                }
            });
            let reply = crate::platform::android::strings("rommFetch", &[url, token, part_str, stop_file.to_str().unwrap_or(""), &size.to_string(), &self.plain.user_agent]);
            done.store(true, Ordering::Relaxed);
            reply
        });
        let _ = std::fs::remove_file(&stop_file);
        progress(std::fs::metadata(part).map_or(0, |m| m.len()));
        match reply.as_deref() {
            Ok("OK") => Fetched::Done,
            Ok(r) if r.starts_with("HTTP ") => Fetched::Status(r[5..].trim().parse().unwrap_or(0)),
            Ok(r @ ("ERR\nunreachable" | "ERR\nname" | "ERR\ncertificate")) => Fetched::without(bridge_reason(r, has_route)),
            Ok("ERR\nstopped") => Fetched::Stopped,
            Ok("ERR\nnospace") => Fetched::NoSpace,
            Ok("ERR\nwrite") => Fetched::CantWrite,
            _ if stop.load(Ordering::Relaxed) => Fetched::Stopped,
            _ => Fetched::Broke,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_servers_name_is_looked_up_without_a_request() {
        for url in ["https://127.0.0.1/api2", "http://127.0.0.1:8080", "https://user@127.0.0.1"] {
            assert!(name_resolves(url), "{url}");
        }
        assert!(!name_resolves("https://nothing.invalid/api2"));
    }

    #[test]
    fn the_token_goes_through_stdin_quoted() {
        let cfg = curl_config("POST", "http://h:1/api/x?a=1", Some("rmm_abc"), Some(r#"{"code":"1\"2"}"#));
        assert!(cfg.contains("url = \"http://h:1/api/x?a=1\"\n"));
        assert!(cfg.contains("request = \"POST\"\n"));
        assert!(cfg.contains("header = \"Authorization: Bearer rmm_abc\"\n"));
        assert!(cfg.contains(r#"data-binary = "{\"code\":\"1\\\"2\"}""#), "{cfg}");
        assert!(!curl_config("GET", "http://h/", None, None).contains("request"));
    }

    #[test]
    fn the_status_comes_off_the_last_line() {
        assert_eq!(split_status(b"{\"a\":1}\n200"), (b"{\"a\":1}".to_vec(), 200));
        assert_eq!(split_status(b"a\nb\n401"), (b"a\nb".to_vec(), 401));
        assert_eq!(split_status(b"000"), (Vec::new(), 0));
        assert_eq!(split_status(b""), (Vec::new(), 0));
    }

    #[test]
    fn http_addresses_come_apart() {
        assert_eq!(split_http("http://192.0.2.10:8080/api/x?y=1"), Some(("192.0.2.10".into(), 8080, "/api/x?y=1".into())));
        assert_eq!(split_http("http://romm.home"), Some(("romm.home".into(), 80, "/".into())));
        assert_eq!(split_http("http://[2001:db8::1]:81/a"), Some(("2001:db8::1".into(), 81, "/a".into())));
        assert_eq!(split_http("http://h?x"), Some(("h".into(), 80, "/?x".into())));
        assert_eq!(split_http("https://h/"), None);
        assert_eq!(split_http("http://user@h/"), None);
        assert_eq!(split_http("http://h:port/"), None);
    }

    #[test]
    fn redirects_keep_the_token_on_its_host() {
        assert!(same_host("http://a:8080/x", "http://A:8080/y"));
        assert!(!same_host("http://a:8080/x", "http://b:8080/x"));
        assert!(!same_host("http://a:8080/x", "http://a:80/x"));
        assert_eq!(join_location("http://a:8080/x", "/api/y").as_deref(), Some("http://a:8080/api/y"));
        assert_eq!(join_location("http://a/x", "https://a/x").as_deref(), Some("https://a/x"));
    }

    #[test]
    fn heads_and_chunked_bodies_are_read() {
        let raw = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nX: y\r\n\r\n5\r\nhello\r\n6;ext\r\n world\r\n0\r\n\r\n";
        let mut r = BufReader::new(&raw[..]);
        let head = read_head(&mut r).unwrap();
        assert_eq!((head.status, head.chunked), (200, true));
        let mut out = Vec::new();
        copy_body(&head, &mut r, &mut out, 100, &mut |_| true).unwrap();
        assert_eq!(out, b"hello world");
        let raw = b"HTTP/1.1 206 Partial Content\r\nContent-Length: 3\r\nContent-Range: bytes 7-9/10\r\n\r\nabcdef";
        let mut r = BufReader::new(&raw[..]);
        let head = read_head(&mut r).unwrap();
        assert_eq!((head.status, head.length, head.range_start), (206, Some(3), Some(7)));
        let mut out = Vec::new();
        copy_body(&head, &mut r, &mut out, 100, &mut |_| true).unwrap();
        assert_eq!(out, b"abc");
        let short = b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nabc";
        let mut r = BufReader::new(&short[..]);
        let head = read_head(&mut r).unwrap();
        assert!(copy_body(&head, &mut r, &mut Vec::new(), 100, &mut |_| true).is_err(), "a body cut short is an error");
        assert!(read_head(&mut BufReader::new(&b"garbage\r\n\r\n"[..])).is_err());
    }

    /// What a server sends is read like a file from the card: an answer's bytes through the shared faults (missing, empty,
    /// cut, flipped, another encoding) never panic, and the good one is read whole.
    #[test]
    fn file_source_rule_http_answers() {
        let seed = b"HTTP/1.1 200 OK\r\nContent-Length: 11\r\nContent-Type: application/json\r\n\r\n{\"ok\":true}";
        let chunked = b"HTTP/1.1 206 Partial Content\r\nTransfer-Encoding: chunked\r\nContent-Range: bytes 4-9/10\r\n\r\n6\r\nVOXELS\r\n0\r\n\r\n";
        for seed in [&seed[..], &chunked[..]] {
            for (label, bytes) in crate::file_faults::faults(seed) {
                let bytes = bytes.unwrap_or_default();
                let mut r = BufReader::new(&bytes[..]);
                let Ok(head) = read_head(&mut r) else { continue };
                let mut out = Vec::new();
                let got = copy_body(&head, &mut r, &mut out, 1 << 20, &mut |_| true);
                if label == "valid" {
                    assert!(got.is_ok() && (out == b"{\"ok\":true}" || out == b"VOXELS"), "{label}: {out:?}");
                }
            }
        }
    }

    /// Each way to the server through a curl that ends with `exit` (None: there is no curl): what the player is told.
    fn told(exit: Option<i32>, online: bool) -> String {
        let dir = crate::testutil::TestDir::new("romm-curl");
        if let Some(code) = exit {
            // As the real one: no answer is the status 000.
            crate::testutil::write_executable(&dir.join("curl"), format!("#!/bin/sh\nprintf '\\n000'\nexit {code}\n"));
        }
        let save = dir.join("save.srm");
        std::fs::write(&save, b"level 3").unwrap();
        let net = Curl::found_in(&dir.join(""), online);
        let call = net.call("GET", "https://romm.example/api/heartbeat", Some("tok"), None);
        let upload = net.upload("https://romm.example/api/saves", "tok", "saveFile", "Golden Sun.srm", &save);
        assert_eq!((call.status, upload.status), (0, 0), "curl {exit:?}: never taken for an answer");
        let part = dir.join("game.part");
        let fetched = match net.fetch("https://romm.example/game", "tok", &part, 9, &AtomicBool::new(false), &|_| ()) {
            Fetched::Unreachable => Failure::Unreachable,
            Fetched::Unanswered(why) => why,
            other => panic!("curl {exit:?}: {other:?}"),
        };
        let whys = [call.failure().unwrap(), upload.failure().unwrap(), fetched];
        assert!(whys.iter().all(|f| *f == whys[0] && f.no_answer()), "curl {exit:?}: every way says the same: {whys:?}");
        whys[0].words()
    }

    #[test]
    fn no_answer_says_what_the_player_can_do() {
        let as_ever = "Can't reach your RomM server. Check Wi-Fi and that the server is on.";
        assert_eq!(told(None, true), "This system has no secure download tool, so RomM can't connect.");
        assert_eq!(told(Some(6), true), "That name wasn't found on your network. Try the server's IP address.");
        assert_eq!(told(Some(6), false), as_ever, "without a network no name is found");
        assert_eq!(told(Some(60), true), "Your server's certificate isn't trusted here. Check the clock, or use a trusted certificate.");
        for code in [7, 28] {
            assert_eq!(told(Some(code), true), as_ever, "curl {code}");
        }
    }

    /// The plain client (Android at home) knows a name without an address too (RFC 6761: `.invalid` never has one).
    #[test]
    fn a_name_nobody_knows_is_told_from_a_server_that_is_off() {
        let plain = Plain::new();
        let unknown = plain.send("GET", "http://romm.invalid/", None, None, 0).err().unwrap();
        assert_eq!(plain_reason(&unknown, || true), Failure::UnknownName);
        assert_eq!(plain_reason(&unknown, || false), Failure::Unreachable);
        // A port that was just given back: nobody listens there.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let off = plain.send("GET", &format!("http://127.0.0.1:{port}/"), None, None, 0).err().unwrap();
        assert_eq!(plain_reason(&off, || true), Failure::Unreachable);
        // A download that goes on from its part says it as well, and the part stays as it is.
        let dir = crate::testutil::TestDir::new("romm-resume-name");
        let part = dir.join("game.part");
        std::fs::write(&part, b"half").unwrap();
        let go = |url: &str| plain.fetch(url, "tok", &part, 9, &AtomicBool::new(false), &|_| ());
        assert_eq!(go("http://romm.invalid/game"), Fetched::without(name_not_found(has_route())));
        assert_eq!(go(&format!("http://127.0.0.1:{port}/game")), Fetched::Broke);
        assert_eq!(std::fs::read(&part).unwrap(), b"half");
    }

    /// A `.curlrc` in the home folder changes none of the three requests. This one would write every header into a file.
    #[test]
    fn a_curlrc_at_home_never_reaches_the_requests() {
        use crate::testutil::{HttpMock, Reply};
        let real = std::env::split_paths(&std::env::var_os("PATH").unwrap()).map(|d| d.join("curl")).find(|c| c.is_file()).expect("this test needs a curl");
        let dir = crate::testutil::TestDir::new("romm-curlrc");
        let (home, bin, trace) = (dir.join("home"), dir.join("bin"), dir.join("trace"));
        std::fs::create_dir_all(&home).unwrap();
        std::fs::create_dir_all(&bin).unwrap();
        std::fs::write(home.join(".curlrc"), format!("trace-ascii = \"{}\"\n", trace.display())).unwrap();
        // The real curl, at home in that folder.
        let there = bin.join("curl");
        crate::testutil::write_executable(&there, format!("#!/bin/sh\nunset CURL_HOME XDG_CONFIG_HOME\nHOME='{}'\nexport HOME\nexec '{}' \"$@\"\n", home.display(), real.display()));
        let mock = HttpMock::new(vec![("/ask".into(), Reply::ok(b"{}".to_vec())), ("/save".into(), Reply::ok(b"{}".to_vec())), ("/game".into(), Reply::ok(b"rom".to_vec()))]);
        assert!(std::process::Command::new(&there).args(["-sS", &format!("{}/ask", mock.url)]).output().unwrap().status.success());
        assert!(trace.is_file(), "curl reads that file when nothing keeps it from it");
        std::fs::remove_file(&trace).unwrap();

        let net = Curl::found_in(&bin, true);
        assert_eq!(net.call("GET", &format!("{}/ask", mock.url), Some("tok"), None), Answer { status: 200, body: b"{}".to_vec() });
        let part = dir.join("game.part");
        assert_eq!(net.fetch(&format!("{}/game", mock.url), "tok", &part, 3, &AtomicBool::new(false), &|_| ()), Fetched::Done);
        assert_eq!(std::fs::read(&part).unwrap(), b"rom");
        assert_eq!(net.upload(&format!("{}/save", mock.url), "tok", "saveFile", "Golden Sun.srm", &part).status, 200);
        assert_eq!(mock.asked(), 4);
        assert!(!trace.exists(), "a request wrote its headers where .curlrc said");
    }

    /// The names are Java's (`RommHttp.why`, scripts/android/test/RommHttpTest.java).
    #[test]
    fn the_bridges_reasons_are_the_same() {
        assert_eq!(bridge_reason("ERR\nname", || true), Failure::UnknownName);
        assert_eq!(bridge_reason("ERR\nname", || false), Failure::Unreachable);
        assert_eq!(bridge_reason("ERR\ncertificate", || true), Failure::Untrusted);
        assert_eq!(parse_bridge("ERR\ncertificate").failure(), Some(Failure::Untrusted));
        for other in ["ERR\nunreachable", "ERR\ntoo many redirects", "ERR\n", ""] {
            assert_eq!(bridge_reason(other, || true), Failure::Unreachable, "{other:?}");
        }
        // A server's own answer is never read as one of our reasons.
        assert_eq!(Answer { status: 200, body: b"certificate".to_vec() }.failure(), None);
        assert_eq!(Answer { status: 502, body: b"name".to_vec() }.failure(), Some(Failure::Server(502)));
    }

    #[test]
    fn the_bridges_answer_becomes_an_answer() {
        assert_eq!(parse_bridge("OK\n200\n{}"), Answer { status: 200, body: b"{}".to_vec() });
        assert_eq!(parse_bridge("OK\n401\n").status, 401);
        for none in ["", "ERR\nunreachable", "OK\nx\n", "OK\n0\n"] {
            assert_eq!(parse_bridge(none).status, 0, "{none:?}");
        }
    }

    #[test]
    fn multipart_upload_with_fields_encodes_manifest_and_file_safely() {
        let manifest = r#"{"rom_file_id":101,"channel_id":"ch-1","expected_current_id":10}"#;
        let (ct, body) = multipart_with_fields(&[("manifest", manifest)], "save", "Golden Sun.srm", b"SRAMDATA");
        assert!(ct.starts_with("multipart/form-data; boundary=pocket-ui-"), "{ct}");
        let text = String::from_utf8(body).unwrap();
        assert!(text.contains("Content-Disposition: form-data; name=\"manifest\"\r\n\r\n"));
        assert!(text.contains(manifest));
        assert!(text.contains("Content-Disposition: form-data; name=\"save\"; filename=\"Golden Sun.srm\"\r\n"));
        assert!(text.contains("SRAMDATA"));

        let cfg = Curl::upload_config("http://romm/api/snapshots", "tok", &[("manifest", manifest)], "save", "Golden Sun.srm", Path::new("/tmp/up-7")).unwrap();
        assert!(cfg.contains("form-string = \"manifest={\\\"rom_file_id\\\":101"), "{cfg}");
        assert!(cfg.contains("form = \"save=@\\\"/tmp/up-7\\\";filename=\\\"Golden Sun.srm\\\"\""), "{cfg}");

        let enc = encode_upload_fields(&[("manifest", manifest)]);
        assert_eq!(enc, format!("8:{}\nmanifest{manifest}", manifest.len()));
    }
}
