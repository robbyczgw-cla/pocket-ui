//! Shared i3/Sway IPC server framing, command/criteria parsing and event push.
//!
//! Used by `pocket-fb` on framebuffer handhelds, by `pocket-kwin` on KWin sessions, and by
//! protocol contract tests so every compositor bridge speaks the exact same wire format and
//! criteria grammar as `control.rs`, `second_screen.rs`, `display_out.rs` and `standalone.rs`.

use std::ffi::OsString;
use std::io::{self, ErrorKind, Read, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;
use std::time::Duration;

pub use crate::control::ipc::{
    EVENT_OUTPUT, GET_OUTPUTS, GET_TREE, GET_VERSION, GET_WORKSPACES, MAGIC, RUN_COMMAND, SUBSCRIBE,
};

/// Fixed wire header size: 6-byte magic + 4-byte length + 4-byte message kind.
pub const HEADER_LEN: usize = 14;
/// Hard ceiling for a single incoming client payload (1 MiB) to bound per-connection memory.
pub const MAX_PAYLOAD_LEN: usize = 1 << 20;
/// Bounded write timeout when replying or pushing output events to a connected client.
pub const WRITE_TIMEOUT: Duration = Duration::from_millis(200);
/// Default payload sent on `EVENT_OUTPUT` notifications.
pub const OUTPUT_EVENT_PAYLOAD: &[u8] = br#"{"change":"unspecified"}"#;

/// Parsed Sway/i3 window criteria covering every pattern emitted by pocket-ui.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Criteria {
    ConId(i64),
    Pid(i32),
    AppIdExact(String),
    AppIdNot(Vec<String>),
    ClassAny,
    ClassExact(String),
}

impl Criteria {
    /// Parses the inside of `[...]` (without surrounding brackets).
    pub fn parse(raw: &str) -> Option<Criteria> {
        let s = raw.trim();
        if let Some(id) = s.strip_prefix("con_id=") {
            return id.trim().parse::<i64>().ok().map(Criteria::ConId);
        }
        if let Some(pid) = s.strip_prefix("pid=") {
            return pid.trim().parse::<i32>().ok().map(Criteria::Pid);
        }
        if let Some(want) = s.strip_prefix("class=") {
            let unquoted = unquote(want.trim())?;
            return Some(if unquoted == ".*" {
                Criteria::ClassAny
            } else {
                Criteria::ClassExact(unquoted.to_string())
            });
        }
        if let Some(want) = s.strip_prefix("app_id=") {
            let unquoted = unquote(want.trim())?;
            if let Some(inner) = unquoted.strip_prefix("^(?!").and_then(|w| w.strip_suffix("$).*")) {
                let excluded = parse_negated_app_ids(inner)?;
                return Some(Criteria::AppIdNot(excluded));
            }
            // `^name$` is how one window is named where `app_id` is a regular expression.
            let exact = unquoted.strip_prefix('^').and_then(|w| w.strip_suffix('$')).unwrap_or(unquoted);
            return Some(Criteria::AppIdExact(exact.to_string()));
        }
        None
    }

    /// Evaluates this criteria against one window's container id, pid, Wayland `app_id` and X11 `class`.
    pub fn matches(&self, con_id: i64, pid: Option<i32>, app_id: Option<&str>, class: Option<&str>) -> bool {
        match self {
            Criteria::ConId(id) => con_id == *id,
            Criteria::Pid(p) => pid == Some(*p),
            Criteria::AppIdExact(want) => app_id == Some(want.as_str()),
            Criteria::AppIdNot(excluded) => app_id.is_some_and(|a| !excluded.iter().any(|ex| ex == a)),
            Criteria::ClassAny => class.is_some_and(|c| !c.is_empty()),
            Criteria::ClassExact(want) => class == Some(want.as_str()),
        }
    }
}

fn unquote(s: &str) -> Option<&str> {
    if let Some(inner) = s.strip_prefix('"') {
        inner.strip_suffix('"')
    } else if !s.is_empty() {
        Some(s)
    } else {
        None
    }
}

/// Expands the negative-lookahead patterns `control.rs` emits without pulling in a regex crate:
/// - `pocket-ui` -> `["pocket-ui"]`
/// - `pocket-ui(-second)?` -> `["pocket-ui", "pocket-ui-second"]`
/// - `(pocket-ui|pocket-ui-second|drastic)` -> `["pocket-ui", "pocket-ui-second", "drastic"]`
fn parse_negated_app_ids(inner: &str) -> Option<Vec<String>> {
    if inner.is_empty() {
        return None;
    }
    if let Some(group) = inner.strip_prefix('(').and_then(|s| s.strip_suffix(')')) {
        let items: Vec<String> = group.split('|').map(str::to_string).collect();
        if items.iter().any(String::is_empty) {
            return None;
        }
        return Some(items);
    }
    if let Some(before_q) = inner.strip_suffix(")?") {
        let open = before_q.rfind('(')?;
        let prefix = &before_q[..open];
        let opt = &before_q[open + 1..];
        if prefix.is_empty() || opt.is_empty() {
            return None;
        }
        return Some(vec![prefix.to_string(), format!("{prefix}{opt}")]);
    }
    Some(vec![inner.to_string()])
}

/// Splits a Sway command line at `;` outside double quotes.
pub fn split_commands(line: &str) -> Vec<String> {
    let (mut out, mut now, mut quote) = (Vec::new(), String::new(), false);
    for c in line.chars() {
        match c {
            '"' => {
                quote = !quote;
                now.push(c);
            }
            ';' if !quote => out.push(std::mem::take(&mut now)),
            _ => now.push(c),
        }
    }
    out.push(now);
    out.into_iter().map(|c| c.trim().to_string()).filter(|c| !c.is_empty()).collect()
}

/// Splits a comma-separated action list outside double quotes.
pub fn split_actions(actions: &str) -> Vec<String> {
    let (mut out, mut now, mut quote) = (Vec::new(), String::new(), false);
    for c in actions.chars() {
        match c {
            '"' => {
                quote = !quote;
                now.push(c);
            }
            ',' if !quote => out.push(std::mem::take(&mut now)),
            _ => now.push(c),
        }
    }
    out.push(now);
    out.into_iter().map(|c| c.trim().to_string()).filter(|c| !c.is_empty()).collect()
}

/// Splits `[criteria] actions` into its bracketed criteria string and trailing actions.
/// Commands without a leading `[` (such as `for_window [...] ...` or `output ...`) return `(None, command)`.
pub fn parse_command(command: &str) -> (Option<String>, String) {
    let trimmed = command.trim();
    if let Some(rest) = trimmed.strip_prefix('[') {
        let mut quote = false;
        for (idx, ch) in rest.char_indices() {
            match ch {
                '"' => quote = !quote,
                ']' if !quote => {
                    return (Some(rest[..idx].to_string()), rest[idx + 1..].trim().to_string());
                }
                _ => {}
            }
        }
    }
    (None, trimmed.to_string())
}

/// Backend hooks implemented by any compositor bridge serving Sway IPC.
pub trait IpcHandler {
    fn version(&self) -> serde_json::Value;
    fn workspaces(&self) -> serde_json::Value;
    fn outputs(&self) -> serde_json::Value;
    fn tree(&self) -> serde_json::Value;
    fn run_action(&mut self, criteria: Option<&Criteria>, action: &str, peer_pid: Option<i32>) -> bool;

    /// Whether the refusal of `action` just now only holds for the moment: the answer says so ([`ipc::NOT_NOW`](crate::control::ipc::NOT_NOW)).
    fn refused_for_now(&self, _action: &str) -> bool {
        false
    }
}

/// Lifecycle state returned by [`serve_conn`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ConnState {
    /// Connection remains open and waiting for further requests.
    Open,
    /// Connection is subscribed to `EVENT_OUTPUT` notifications and remains open.
    SubscribedOutput,
    /// Peer disconnected, violated framing/size limits, or failed to accept a reply.
    Closed,
}

/// Per-client IPC socket and framing buffer.
pub struct IpcConn {
    stream: UnixStream,
    input: Vec<u8>,
    peer_pid: Option<i32>,
    subscribed_output: bool,
}

impl IpcConn {
    pub fn new(stream: UnixStream) -> Self {
        let _ = stream.set_nonblocking(true);
        let peer_pid = peer_pid(&stream);
        Self {
            stream,
            input: Vec::new(),
            peer_pid,
            subscribed_output: false,
        }
    }

    pub fn stream(&self) -> &UnixStream {
        &self.stream
    }

    pub fn into_stream(self) -> UnixStream {
        self.stream
    }

    pub fn peer_pid(&self) -> Option<i32> {
        self.peer_pid
    }

    pub fn is_subscribed_output(&self) -> bool {
        self.subscribed_output
    }

    /// Writes one framed i3-ipc message with a bounded write timeout.
    pub fn send_frame(&mut self, kind: u32, payload: &[u8]) -> bool {
        write_frame(&mut self.stream, kind, payload)
    }

    /// Pushes an `EVENT_OUTPUT` notification if this client subscribed to output events.
    pub fn send_output_event(&mut self) -> bool {
        if !self.subscribed_output {
            return true;
        }
        self.send_frame(EVENT_OUTPUT, OUTPUT_EVENT_PAYLOAD)
    }
}

impl AsRawFd for IpcConn {
    fn as_raw_fd(&self) -> RawFd {
        self.stream.as_raw_fd()
    }
}

/// Encodes one i3-ipc wire frame.
pub fn encode_frame(kind: u32, payload: &[u8]) -> Vec<u8> {
    let mut msg = Vec::with_capacity(HEADER_LEN + payload.len());
    msg.extend_from_slice(MAGIC);
    msg.extend_from_slice(&(payload.len() as u32).to_ne_bytes());
    msg.extend_from_slice(&kind.to_ne_bytes());
    msg.extend_from_slice(payload);
    msg
}

fn write_frame(stream: &mut UnixStream, kind: u32, payload: &[u8]) -> bool {
    let msg = encode_frame(kind, payload);
    let _ = stream.set_nonblocking(false);
    let _ = stream.set_write_timeout(Some(WRITE_TIMEOUT));
    let sent = stream.write_all(&msg).is_ok();
    let _ = stream.set_nonblocking(true);
    sent
}

/// Binds a Unix listener at a temporary `<path>.bind` path and atomically renames it into place,
/// so the socket path appearing guarantees `connect()` will succeed immediately.
pub fn listen_atomic(path: &Path) -> io::Result<UnixListener> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != ErrorKind::NotFound => return Err(e),
        _ => {}
    }
    let mut temp = OsString::from(path.as_os_str());
    temp.push(".bind");
    let temp_path = std::path::PathBuf::from(temp);
    let _ = std::fs::remove_file(&temp_path);
    let listener = UnixListener::bind(&temp_path)?;
    listener.set_nonblocking(true)?;
    if let Err(e) = std::fs::rename(&temp_path, path) {
        let _ = std::fs::remove_file(&temp_path);
        return Err(e);
    }
    Ok(listener)
}

/// Reads the connected peer's PID via `SO_PEERCRED`.
pub fn peer_pid(stream: &UnixStream) -> Option<i32> {
    let mut cred: libc::ucred = unsafe { std::mem::zeroed() };
    let mut len = std::mem::size_of::<libc::ucred>() as libc::socklen_t;
    // SAFETY: getsockopt writes at most `len` bytes into `cred`.
    let r = unsafe {
        libc::getsockopt(
            stream.as_raw_fd(),
            libc::SOL_SOCKET,
            libc::SO_PEERCRED,
            (&mut cred as *mut libc::ucred).cast(),
            &mut len,
        )
    };
    (r == 0).then_some(cred.pid)
}

/// Executes one `RUN_COMMAND` payload line against `handler` and builds Sway's JSON reply array.
pub fn run_command_line(handler: &mut impl IpcHandler, line: &str, peer_pid: Option<i32>) -> serde_json::Value {
    let mut results = Vec::new();
    for command in split_commands(line) {
        let trimmed = command.trim();
        let (raw_criteria, actions) = parse_command(trimmed);
        // Unclosed leading bracket `[...` is malformed criteria, never a bare action.
        if raw_criteria.is_none() && trimmed.starts_with('[') {
            results.push(invalid_criteria_result());
            continue;
        }
        let parsed_criteria = match raw_criteria.as_deref() {
            Some(raw) => match Criteria::parse(raw) {
                Some(c) => Some(c),
                None => {
                    results.push(invalid_criteria_result());
                    continue;
                }
            },
            None => None,
        };
        if parsed_criteria.is_none() && keeps_commas_unsplit(&actions) {
            let ok = handler.run_action(None, &actions, peer_pid);
            results.push(action_result(handler, &actions, ok));
            continue;
        }
        let parts = split_actions(&actions);
        if parts.is_empty() {
            results.push(action_result(handler, "", false));
            continue;
        }
        for action in parts {
            let ok = handler.run_action(parsed_criteria.as_ref(), &action, peer_pid);
            results.push(action_result(handler, &action, ok));
        }
    }
    serde_json::Value::Array(results)
}

fn keeps_commas_unsplit(action: &str) -> bool {
    let verb = action.split_whitespace().next().unwrap_or("");
    matches!(verb, "for_window" | "no_focus" | "pocket_grab")
}

fn invalid_criteria_result() -> serde_json::Value {
    serde_json::json!({"success": false, "error": concat!("Invalid ", "criteria.")})
}

fn action_result(handler: &impl IpcHandler, action: &str, ok: bool) -> serde_json::Value {
    if ok {
        serde_json::json!({"success": true})
    } else if handler.refused_for_now(action) {
        serde_json::json!({"success": false, "error": crate::control::ipc::NOT_NOW})
    } else {
        serde_json::json!({"success": false, "error": "No matching node."})
    }
}

fn handle_subscribe(payload: &str, conn: &mut IpcConn) -> serde_json::Value {
    let Ok(events) = serde_json::from_str::<Vec<String>>(payload) else {
        return serde_json::json!({"success": false});
    };
    if events.is_empty() || !events.iter().all(|e| e == "output") {
        return serde_json::json!({"success": false});
    }
    conn.subscribed_output = true;
    serde_json::json!({"success": true})
}

/// Reads available bytes on `conn`, answers every complete IPC message, and returns its new state.
///
/// Rejects malformed magic headers, payloads larger than [`MAX_PAYLOAD_LEN`], invalid UTF-8 payloads,
/// truncated frames at EOF, and stalled writes by returning [`ConnState::Closed`].
pub fn serve_conn(handler: &mut impl IpcHandler, conn: &mut IpcConn) -> ConnState {
    let mut buf = [0u8; 4096];
    let mut alive = true;
    loop {
        match conn.stream.read(&mut buf) {
            Ok(0) => {
                alive = false;
                break;
            }
            Ok(n) => {
                conn.input.extend_from_slice(&buf[..n]);
                if conn.input.len() >= MAGIC.len() && &conn.input[..MAGIC.len()] != MAGIC {
                    return ConnState::Closed;
                }
                if conn.input.len() >= HEADER_LEN {
                    let len = u32::from_ne_bytes(conn.input[6..10].try_into().unwrap()) as usize;
                    if len > MAX_PAYLOAD_LEN {
                        return ConnState::Closed;
                    }
                }
                if conn.input.len() > HEADER_LEN + MAX_PAYLOAD_LEN {
                    return ConnState::Closed;
                }
            }
            Err(e) if e.kind() == ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == ErrorKind::WouldBlock => break,
            Err(_) => {
                alive = false;
                break;
            }
        }
    }

    while conn.input.len() >= HEADER_LEN {
        if &conn.input[..MAGIC.len()] != MAGIC {
            return ConnState::Closed;
        }
        let len = u32::from_ne_bytes(conn.input[6..10].try_into().unwrap()) as usize;
        let kind = u32::from_ne_bytes(conn.input[10..14].try_into().unwrap());
        if len > MAX_PAYLOAD_LEN {
            return ConnState::Closed;
        }
        if conn.input.len() < HEADER_LEN + len {
            break;
        }
        let payload_bytes: Vec<u8> = conn.input.drain(..HEADER_LEN + len).skip(HEADER_LEN).collect();
        let Ok(payload) = String::from_utf8(payload_bytes) else {
            return ConnState::Closed;
        };
        let answer = match kind {
            RUN_COMMAND => run_command_line(handler, &payload, conn.peer_pid).to_string(),
            GET_WORKSPACES => handler.workspaces().to_string(),
            SUBSCRIBE => handle_subscribe(&payload, conn).to_string(),
            GET_OUTPUTS => handler.outputs().to_string(),
            GET_TREE => handler.tree().to_string(),
            GET_VERSION => handler.version().to_string(),
            _ => "[]".to_string(),
        };
        if !conn.send_frame(kind, answer.as_bytes()) {
            return ConnState::Closed;
        }
    }

    if !alive {
        return ConnState::Closed;
    }
    if conn.subscribed_output {
        ConnState::SubscribedOutput
    } else {
        ConnState::Open
    }
}

/// Pushes an `EVENT_OUTPUT` frame to every subscribed stream and drops any that have disconnected.
pub fn push_output_event(subscribers: &mut Vec<UnixStream>) {
    subscribers.retain_mut(|stream| write_frame(stream, EVENT_OUTPUT, OUTPUT_EVENT_PAYLOAD));
}

/// Pushes an `EVENT_OUTPUT` frame to every subscribed [`IpcConn`] and drops any whose write fails.
pub fn push_output_event_conns(conns: &mut Vec<IpcConn>) {
    conns.retain_mut(|conn| conn.send_output_event());
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::control::ipc;
    use crate::testutil::TestDir;

    struct DummyHandler {
        actions: Vec<(Option<Criteria>, String, Option<i32>)>,
        fail_next: bool,
    }

    impl DummyHandler {
        fn new() -> Self {
            Self { actions: Vec::new(), fail_next: false }
        }
    }

    impl IpcHandler for DummyHandler {
        fn version(&self) -> serde_json::Value {
            serde_json::json!({"major": 1, "minor": 10, "patch": 0, "human_readable": "test-bridge 1.10.0"})
        }
        fn workspaces(&self) -> serde_json::Value {
            serde_json::json!([{"name": "1", "focused": true, "output": "DSI-2"}])
        }
        fn outputs(&self) -> serde_json::Value {
            serde_json::json!([{"name": "DSI-2", "active": true, "power": true, "dpms": true, "modes": []}])
        }
        fn tree(&self) -> serde_json::Value {
            serde_json::json!({"type": "root", "nodes": [{"type": "con", "id": 42, "app_id": "pocket-core", "name": "Game", "pid": 999, "focused": true, "nodes": [], "floating_nodes": []}], "floating_nodes": []})
        }
        fn run_action(&mut self, criteria: Option<&Criteria>, action: &str, peer_pid: Option<i32>) -> bool {
            self.actions.push((criteria.cloned(), action.to_string(), peer_pid));
            if self.fail_next {
                self.fail_next = false;
                return false;
            }
            true
        }
    }

    #[test]
    fn criteria_parses_and_matches_every_pocket_ui_pattern() {
        let con = Criteria::parse("con_id=42").unwrap();
        assert_eq!(con, Criteria::ConId(42));
        assert!(con.matches(42, None, Some("x"), None));
        assert!(!con.matches(41, None, Some("x"), None));

        let pid = Criteria::parse("pid=1234").unwrap();
        assert_eq!(pid, Criteria::Pid(1234));
        assert!(pid.matches(1, Some(1234), Some("azahar"), None));
        assert!(!pid.matches(1, Some(1235), Some("azahar"), None));
        assert!(!pid.matches(1, None, Some("azahar"), None));

        let exact = Criteria::parse(r#"app_id="pocket-ui-second""#).unwrap();
        assert_eq!(exact, Criteria::AppIdExact("pocket-ui-second".into()));
        assert!(exact.matches(1, None, Some("pocket-ui-second"), None));
        assert!(!exact.matches(1, None, Some("pocket-ui"), None));

        assert_eq!(Criteria::parse(r#"app_id="^pocket-ui$""#), Some(Criteria::AppIdExact("pocket-ui".into())), "anchored is the same name");

        let single_not = Criteria::parse(r#"app_id="^(?!pocket-ui$).*""#).unwrap();
        assert_eq!(single_not, Criteria::AppIdNot(vec!["pocket-ui".into()]));
        assert!(single_not.matches(1, None, Some("pocket-core"), None));
        assert!(!single_not.matches(1, None, Some("pocket-ui"), None));

        let dual_not = Criteria::parse(r#"app_id="^(?!pocket-ui(-second)?$).*""#).unwrap();
        assert_eq!(dual_not, Criteria::AppIdNot(vec!["pocket-ui".into(), "pocket-ui-second".into()]));
        assert!(!dual_not.matches(1, None, Some("pocket-ui"), None));
        assert!(!dual_not.matches(1, None, Some("pocket-ui-second"), None));
        assert!(dual_not.matches(1, None, Some("pocket-core"), None));
        assert!(dual_not.matches(1, None, Some("drastic"), None));

        let multi_not = Criteria::parse(r#"app_id="^(?!(pocket-ui|pocket-ui-second|drastic)$).*""#).unwrap();
        assert_eq!(
            multi_not,
            Criteria::AppIdNot(vec!["pocket-ui".into(), "pocket-ui-second".into(), "drastic".into()])
        );
        assert!(!multi_not.matches(1, None, Some("pocket-ui"), None));
        assert!(!multi_not.matches(1, None, Some("pocket-ui-second"), None));
        assert!(!multi_not.matches(1, None, Some("drastic"), None));
        assert!(multi_not.matches(1, None, Some("mgba"), None));
        assert!(!multi_not.matches(1, None, None, Some("XGame")));

        let class_any = Criteria::parse(r#"class=".*""#).unwrap();
        assert_eq!(class_any, Criteria::ClassAny);
        assert!(class_any.matches(1, None, None, Some("RetroArch")));
        assert!(!class_any.matches(1, None, Some("pocket-core"), None));

        let class_exact = Criteria::parse(r#"class="Dolphin""#).unwrap();
        assert_eq!(class_exact, Criteria::ClassExact("Dolphin".into()));
        assert!(class_exact.matches(1, None, None, Some("Dolphin")));
        assert!(!class_exact.matches(1, None, None, Some("Azahar")));

        assert!(Criteria::parse("pid=abc").is_none());
        assert!(Criteria::parse("con_id=nope").is_none());
        assert!(Criteria::parse("unknown=\"x\"").is_none());
        assert!(Criteria::parse(r#"app_id="^(?!()$).*""#).is_none());
    }

    #[test]
    fn all_six_ipc_message_types_and_output_event_push_work_end_to_end() {
        let dir = TestDir::new("sway-ipc-6");
        let sock = dir.join("bridge.sock");
        let listener = listen_atomic(&sock).unwrap();

        let (stop_tx, stop_rx) = std::sync::mpsc::channel::<()>();
        let (push_tx, push_rx) = std::sync::mpsc::channel::<()>();
        let server_thread = std::thread::spawn(move || {
            let mut handler = DummyHandler::new();
            let mut conns: Vec<IpcConn> = Vec::new();
            let mut subscribers: Vec<UnixStream> = Vec::new();
            let deadline = std::time::Instant::now() + Duration::from_secs(5);
            while stop_rx.try_recv().is_err() && std::time::Instant::now() < deadline {
                while let Ok((stream, _)) = listener.accept() {
                    conns.push(IpcConn::new(stream));
                }
                let mut i = 0;
                while i < conns.len() {
                    match serve_conn(&mut handler, &mut conns[i]) {
                        ConnState::Closed => {
                            conns.remove(i);
                        }
                        ConnState::SubscribedOutput => {
                            let c = conns.remove(i);
                            subscribers.push(c.into_stream());
                        }
                        ConnState::Open => {
                            i += 1;
                        }
                    }
                }
                if push_rx.try_recv().is_ok() {
                    push_output_event(&mut subscribers);
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            handler.actions
        });

        let timeout = Duration::from_secs(3);

        // 1. RUN_COMMAND
        let cmd = r#"for_window [app_id="^(?!pocket-ui(-second)?$).*"] fullscreen enable, focus; [pid=999] focus, fullscreen enable"#;
        let reply = ipc::request_at(&sock, RUN_COMMAND, cmd, timeout).unwrap();
        assert!(ipc::all_succeeded(&reply), "reply: {}", String::from_utf8_lossy(&reply));

        // 2. GET_WORKSPACES
        let ws = ipc::request_at(&sock, GET_WORKSPACES, "", timeout).unwrap();
        assert_eq!(crate::display_out::focused_output(&ws).as_deref(), Some("DSI-2"));

        // 3. GET_OUTPUTS
        let outs = ipc::request_at(&sock, GET_OUTPUTS, "", timeout).unwrap();
        let parsed = crate::display_out::parse_outputs(&outs);
        assert_eq!(parsed.len(), 1);
        assert_eq!(parsed[0].name, "DSI-2");

        // 4. GET_TREE
        let tree = ipc::request_at(&sock, GET_TREE, "", timeout).unwrap();
        let tree_val: serde_json::Value = serde_json::from_slice(&tree).unwrap();
        assert_eq!(tree_val["nodes"][0]["id"], 42);

        // 5. GET_VERSION
        let ver = ipc::request_at(&sock, GET_VERSION, "", timeout).unwrap();
        let ver_val: serde_json::Value = serde_json::from_slice(&ver).unwrap();
        assert_eq!(ver_val["human_readable"], "test-bridge 1.10.0");

        // 6. SUBSCRIBE + EVENT_OUTPUT
        let mut sub = UnixStream::connect(&sock).unwrap();
        sub.set_read_timeout(Some(timeout)).unwrap();
        sub.write_all(&encode_frame(SUBSCRIBE, br#"["output"]"#)).unwrap();
        let mut head = [0u8; HEADER_LEN];
        sub.read_exact(&mut head).unwrap();
        assert_eq!(&head[..6], MAGIC);
        assert_eq!(u32::from_ne_bytes(head[10..14].try_into().unwrap()), SUBSCRIBE);
        let len = u32::from_ne_bytes(head[6..10].try_into().unwrap()) as usize;
        let mut body = vec![0u8; len];
        sub.read_exact(&mut body).unwrap();
        assert_eq!(serde_json::from_slice::<serde_json::Value>(&body).unwrap()["success"], true);

        push_tx.send(()).unwrap();
        sub.read_exact(&mut head).unwrap();
        assert_eq!(u32::from_ne_bytes(head[10..14].try_into().unwrap()), EVENT_OUTPUT);
        let ev_len = u32::from_ne_bytes(head[6..10].try_into().unwrap()) as usize;
        let mut ev_body = vec![0u8; ev_len];
        sub.read_exact(&mut ev_body).unwrap();
        assert_eq!(ev_body, OUTPUT_EVENT_PAYLOAD);
        drop(sub);

        let _ = stop_tx.send(());
        let actions = server_thread.join().unwrap();
        assert_eq!(actions.len(), 3);
        assert_eq!(actions[0].0, None);
        assert_eq!(actions[0].1, r#"for_window [app_id="^(?!pocket-ui(-second)?$).*"] fullscreen enable, focus"#);
        assert_eq!(actions[0].2, Some(std::process::id() as i32));
        assert_eq!(actions[1].0, Some(Criteria::Pid(999)));
        assert_eq!(actions[1].1, "focus");
        assert_eq!(actions[2].0, Some(Criteria::Pid(999)));
        assert_eq!(actions[2].1, "fullscreen enable");
    }

    #[test]
    fn oversize_frames_bad_magic_and_truncated_eof_close_cleanly() {
        let mut handler = DummyHandler::new();

        // Oversize length header (> MAX_PAYLOAD_LEN) closes immediately without waiting for payload.
        let (srv, mut cli) = UnixStream::pair().unwrap();
        let mut conn = IpcConn::new(srv);
        let mut header = Vec::new();
        header.extend_from_slice(MAGIC);
        header.extend_from_slice(&((MAX_PAYLOAD_LEN as u32) + 1).to_ne_bytes());
        header.extend_from_slice(&RUN_COMMAND.to_ne_bytes());
        cli.write_all(&header).unwrap();
        assert_eq!(serve_conn(&mut handler, &mut conn), ConnState::Closed);

        // Bad magic header closes immediately.
        let (srv, mut cli) = UnixStream::pair().unwrap();
        let mut conn = IpcConn::new(srv);
        cli.write_all(b"nope!!00000000").unwrap();
        assert_eq!(serve_conn(&mut handler, &mut conn), ConnState::Closed);

        // Truncated frame followed by EOF closes cleanly without invoking handler.
        let (srv, mut cli) = UnixStream::pair().unwrap();
        let mut conn = IpcConn::new(srv);
        let frame = encode_frame(RUN_COMMAND, b"output * power off");
        cli.write_all(&frame[..frame.len() - 4]).unwrap();
        drop(cli);
        assert_eq!(serve_conn(&mut handler, &mut conn), ConnState::Closed);
        assert!(handler.actions.is_empty());

        // Malformed criteria inside RUN_COMMAND fails safely without running bare action.
        let res = run_command_line(&mut handler, "[pid=bad] kill; [unclosed focus", None);
        assert!(!ipc::all_succeeded(res.to_string().as_bytes()));
        assert!(handler.actions.is_empty());

        // Unsupported SUBSCRIBE topic replies success:false and does not mark subscribed.
        let (srv, mut cli) = UnixStream::pair().unwrap();
        let mut conn = IpcConn::new(srv);
        cli.write_all(&encode_frame(SUBSCRIBE, br#"["window"]"#)).unwrap();
        assert_eq!(serve_conn(&mut handler, &mut conn), ConnState::Open);
        assert!(!conn.is_subscribed_output());
    }

    #[test]
    fn listen_atomic_replaces_stale_socket_and_leaves_no_temp_file() {
        let dir = TestDir::new("atomic-listen");
        let sock = dir.join("ipc.sock");
        std::fs::write(&sock, b"stale").unwrap();
        let _listener = listen_atomic(&sock).unwrap();
        assert!(sock.exists());
        assert!(!dir.join("ipc.sock.bind").exists());
    }
}
