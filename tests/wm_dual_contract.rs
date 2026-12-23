//! Parametrized cross-WM dual-contract test suite.
//!
//! Runs the exact same eight contract areas (focus/pause cycle, standalone IPC, dual-screen
//! placement and `no_focus`, `second_screen::Controller` power state machine, partial-failure and
//! reconnect resilience, TV-out `SUBSCRIBE`/`EVENT_OUTPUT`, DPMS/recovery, `pocket_grab`, and
//! clean shutdown) against both:
//! - `WmTarget::ReferenceSway`: an independent in-process reference Sway IPC server, and
//! - `WmTarget::PocketKwin`: the real compiled `pocket-kwin` binary (`--backend fake`).
#![cfg(target_os = "linux")]

use std::collections::HashSet;
use std::fs::File;
use std::io::{BufRead, BufReader, ErrorKind, Read, Write};
use std::os::fd::AsRawFd;
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{mpsc, Arc, Mutex};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use pocket_ui::control::{self, ipc};
use pocket_ui::display_out;
use pocket_ui::second_screen::{self, Controller, Power};
use pocket_ui::sway_ipc_server::{
    encode_frame, listen_atomic, push_output_event_conns, serve_conn, ConnState, Criteria,
    IpcConn, IpcHandler, EVENT_OUTPUT, GET_OUTPUTS, GET_TREE, GET_VERSION, GET_WORKSPACES,
    HEADER_LEN, MAGIC, OUTPUT_EVENT_PAYLOAD, RUN_COMMAND, SUBSCRIBE,
};
use pocket_ui::wm_contract::{
    outputs_json, tree_json_with_default_output, version_json, workspaces_json, ContractAction,
    DualRule, ModeRecord, OutputRecord, OutputTarget, RectRecord, VersionRecord, WindowRecord,
    WorkspaceRecord,
};
use serde_json::{json, Value};

#[path = "../src/test_clock.rs"]
mod test_clock;

const POCKET_KWIN_BIN: &str = env!("CARGO_BIN_EXE_pocket-kwin");

/// Process-global lock because `control::*` and `second_screen::Controller` read `SWAYSOCK` and
/// `POCKETUI_*` from the process environment.
static ENV_LOCK: Mutex<()> = Mutex::new(());

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum WmTarget {
    ReferenceSway,
    PocketKwin,
}

#[derive(Clone, Debug)]
struct WinSnap {
    output: Option<String>,
    fullscreen: bool,
    active: bool,
    visible: bool,
}

struct EnvGuard {
    saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
}

impl EnvGuard {
    fn new(keys: &[&'static str]) -> Self {
        let saved = keys.iter().map(|&k| (k, std::env::var_os(k))).collect();
        Self { saved }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (k, v) in &self.saved {
            match v {
                Some(val) => std::env::set_var(k, val),
                None => std::env::remove_var(k),
            }
        }
    }
}

// ---------------------------------------------------------------------------
// Independent reference Sway IPC server (oracle for cross-WM parity)
// ---------------------------------------------------------------------------

#[derive(Clone, Debug)]
struct SwayWindow {
    uuid: String,
    con_id: i64,
    app_id: Option<String>,
    class: Option<String>,
    title: String,
    pid: Option<i32>,
    output: Option<String>,
    active: bool,
    fullscreen: bool,
    in_scratchpad: bool,
}

struct ReferenceSwayState {
    next_id: i64,
    windows: Vec<SwayWindow>,
    outputs: Vec<OutputRecord>,
    focused_output: Option<String>,
    rules: Vec<DualRule>,
    last_focused_uuid: Option<String>,
    fail_next_power_on: bool,
    outputs_dirty: bool,
    rule_install_count: usize,
}

impl ReferenceSwayState {
    fn new() -> Self {
        let mode = ModeRecord {
            width: 1024,
            height: 768,
            refresh: 60000,
        };
        let outputs = vec![
            OutputRecord {
                name: "DSI-2".into(),
                make: "RefSway".into(),
                model: "Top".into(),
                active: true,
                power: true,
                transform: "normal".into(),
                scale: 1.0,
                rect: RectRecord {
                    x: 0,
                    y: 0,
                    width: 1024,
                    height: 768,
                },
                current_mode: Some(mode),
                modes: vec![mode],
            },
            OutputRecord {
                name: "DSI-1".into(),
                make: "RefSway".into(),
                model: "Bottom".into(),
                active: true,
                power: true,
                transform: "normal".into(),
                scale: 1.0,
                rect: RectRecord {
                    x: 0,
                    y: 768,
                    width: 1024,
                    height: 768,
                },
                current_mode: Some(mode),
                modes: vec![mode],
            },
        ];
        Self {
            next_id: 200,
            windows: Vec::new(),
            outputs,
            focused_output: Some("DSI-2".into()),
            rules: Vec::new(),
            last_focused_uuid: None,
            fail_next_power_on: false,
            outputs_dirty: false,
            rule_install_count: 0,
        }
    }

    fn matches_no_focus(&self, w: &SwayWindow) -> bool {
        self.rules.iter().any(|r| match r {
            DualRule::NoFocus { criteria } => {
                criteria.matches(w.con_id, w.pid, w.app_id.as_deref(), w.class.as_deref())
            }
            DualRule::ForWindow { .. } => false,
        })
    }

    fn restore_focus(&mut self) {
        let target = self
            .last_focused_uuid
            .clone()
            .filter(|u| {
                self.windows
                    .iter()
                    .any(|w| w.uuid == *u && !w.in_scratchpad && !self.matches_no_focus(w))
            })
            .or_else(|| {
                self.windows
                    .iter()
                    .find(|w| w.app_id.as_deref() == Some("pocket-ui") && !w.in_scratchpad)
                    .map(|w| w.uuid.clone())
            });
        if let Some(uuid) = target {
            for w in &mut self.windows {
                w.active = w.uuid == uuid;
            }
            if let Some(out) = self
                .windows
                .iter()
                .find(|w| w.uuid == uuid)
                .and_then(|w| w.output.clone())
            {
                self.focused_output = Some(out);
            }
        }
    }

    fn add_window(
        &mut self,
        uuid: &str,
        app_id: Option<&str>,
        class: Option<&str>,
        title: &str,
        pid: Option<i32>,
        active: bool,
        fullscreen: bool,
        output: Option<&str>,
    ) {
        for w in &self.windows {
            if w.active && !w.in_scratchpad && !self.matches_no_focus(w) {
                self.last_focused_uuid = Some(w.uuid.clone());
            }
        }
        let con_id = self.next_id;
        self.next_id += 1;
        if active {
            for w in &mut self.windows {
                w.active = false;
            }
        }
        self.windows.retain(|w| w.uuid != uuid);
        self.windows.push(SwayWindow {
            uuid: uuid.into(),
            con_id,
            app_id: app_id.map(str::to_string),
            class: class.map(str::to_string),
            title: title.into(),
            pid,
            output: output.map(str::to_string),
            active,
            fullscreen,
            in_scratchpad: false,
        });

        let idx = self.windows.len() - 1;
        let no_focus = self.matches_no_focus(&self.windows[idx]);
        let rules = self.rules.clone();
        for rule in &rules {
            if let DualRule::ForWindow { criteria, actions } = rule {
                let matched = {
                    let w = &self.windows[idx];
                    criteria.matches(w.con_id, w.pid, w.app_id.as_deref(), w.class.as_deref())
                };
                if matched {
                    for action in actions {
                        match action {
                            ContractAction::MoveContainerToOutput(out) => {
                                if self.outputs.iter().any(|o| o.name == *out) {
                                    self.windows[idx].output = Some(out.clone());
                                }
                            }
                            ContractAction::Fullscreen(en) => {
                                self.windows[idx].fullscreen = *en;
                            }
                            ContractAction::Focus => {
                                if !no_focus {
                                    for (i, w) in self.windows.iter_mut().enumerate() {
                                        w.active = i == idx;
                                    }
                                    if let Some(out) = self.windows[idx].output.clone() {
                                        self.focused_output = Some(out);
                                    }
                                }
                            }
                            _ => {}
                        }
                    }
                }
            }
        }
        if no_focus && self.windows[idx].active {
            self.windows[idx].active = false;
            self.restore_focus();
        }
    }

    fn apply_action_to_indices(&mut self, idxs: &[usize], action: &ContractAction) -> bool {
        match action {
            ContractAction::Focus => {
                if let Some(&i) = idxs.first() {
                    for (j, w) in self.windows.iter_mut().enumerate() {
                        w.active = j == i;
                    }
                    self.windows[i].in_scratchpad = false;
                    if let Some(out) = self.windows[i].output.clone() {
                        self.focused_output = Some(out);
                    }
                    if !self.matches_no_focus(&self.windows[i]) {
                        self.last_focused_uuid = Some(self.windows[i].uuid.clone());
                    }
                }
                true
            }
            ContractAction::Fullscreen(en) => {
                for &i in idxs {
                    self.windows[i].fullscreen = *en;
                }
                true
            }
            ContractAction::Floating(_) => true,
            ContractAction::Kill => {
                let remove: HashSet<usize> = idxs.iter().copied().collect();
                let mut k = 0;
                self.windows.retain(|_| {
                    let keep = !remove.contains(&k);
                    k += 1;
                    keep
                });
                true
            }
            ContractAction::MoveContainerToOutput(out) => {
                if !self.outputs.iter().any(|o| o.name == *out) {
                    return false;
                }
                for &i in idxs {
                    self.windows[i].output = Some(out.clone());
                }
                true
            }
            ContractAction::MoveScratchpad => {
                for &i in idxs {
                    self.windows[i].in_scratchpad = true;
                    if self.windows[i].active {
                        self.windows[i].active = false;
                        self.restore_focus();
                    }
                }
                true
            }
            ContractAction::ScratchpadShow => {
                // Authentic Sway toggle behavior: showing toggles visibility, which is why
                // `second_screen::power_cmds` emits `move scratchpad` before `scratchpad show`.
                for &i in idxs {
                    self.windows[i].in_scratchpad = !self.windows[i].in_scratchpad;
                    if !self.windows[i].in_scratchpad {
                        if let Some(out) = self.focused_output.clone() {
                            self.windows[i].output = Some(out);
                        }
                        if self.matches_no_focus(&self.windows[i]) {
                            self.windows[i].active = false;
                        }
                    }
                }
                true
            }
            _ => false,
        }
    }
}

fn write_test_png(path: &Path, rgba: [u8; 4]) -> bool {
    let tmp = path.with_extension("png.tmp");
    let Ok(file) = File::create(&tmp) else {
        return false;
    };
    let mut enc = png::Encoder::new(file, 4, 4);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let Ok(mut writer) = enc.write_header() else {
        let _ = std::fs::remove_file(&tmp);
        return false;
    };
    let mut data = Vec::with_capacity(4 * 4 * 4);
    for _ in 0..16 {
        data.extend_from_slice(&rgba);
    }
    if writer.write_image_data(&data).is_err() {
        let _ = std::fs::remove_file(&tmp);
        return false;
    }
    if writer.finish().is_err() {
        let _ = std::fs::remove_file(&tmp);
        return false;
    }
    std::fs::rename(&tmp, path).is_ok()
}

impl IpcHandler for ReferenceSwayState {
    fn version(&self) -> Value {
        version_json(&VersionRecord {
            major: 1,
            minor: 10,
            patch: 0,
            human_readable: "reference-sway 1.10.0".into(),
        })
    }

    fn workspaces(&self) -> Value {
        let out = self
            .focused_output
            .clone()
            .or_else(|| self.outputs.first().map(|o| o.name.clone()))
            .unwrap_or_default();
        workspaces_json(&[WorkspaceRecord {
            name: "1".into(),
            focused: true,
            output: out,
        }])
    }

    fn outputs(&self) -> Value {
        outputs_json(&self.outputs)
    }

    fn tree(&self) -> Value {
        let recs: Vec<WindowRecord> = self
            .windows
            .iter()
            .map(|w| WindowRecord {
                id: w.con_id,
                app_id: w.app_id.clone(),
                class: w.class.clone(),
                name: w.title.clone(),
                pid: w.pid,
                focused: w.active && !w.in_scratchpad,
                visible: !w.in_scratchpad,
                floating: false,
                output: w.output.clone(),
            })
            .collect();
        let def = self.focused_output.as_deref().unwrap_or("DSI-2");
        tree_json_with_default_output(def, &recs)
    }

    fn run_action(
        &mut self,
        criteria: Option<&Criteria>,
        action_str: &str,
        _peer_pid: Option<i32>,
    ) -> bool {
        let Some(action) = ContractAction::parse(action_str) else {
            return false;
        };
        match action {
            ContractAction::ForWindow {
                criteria: crit,
                actions: sub_actions,
            } => {
                if matches!(&crit, Criteria::AppIdExact(a) if a == "pocket-ui-second")
                    && sub_actions
                        .iter()
                        .any(|a| matches!(a, ContractAction::MoveContainerToOutput(_)))
                {
                    self.rule_install_count += 1;
                }
                let rule = DualRule::ForWindow {
                    criteria: crit,
                    actions: sub_actions,
                };
                if !self.rules.contains(&rule) {
                    self.rules.push(rule);
                }
                true
            }
            ContractAction::NoFocus { criteria: crit } => {
                let rule = DualRule::NoFocus { criteria: crit };
                if !self.rules.contains(&rule) {
                    self.rules.push(rule);
                }
                true
            }
            ContractAction::OutputPower { target, on } => {
                if on && self.fail_next_power_on {
                    self.fail_next_power_on = false;
                    return false;
                }
                match target {
                    OutputTarget::All => {
                        for o in &mut self.outputs {
                            o.power = on;
                        }
                        true
                    }
                    OutputTarget::Named(name) => {
                        let Some(o) = self.outputs.iter_mut().find(|o| o.name == name) else {
                            return false;
                        };
                        o.power = on;
                        true
                    }
                }
            }
            ContractAction::OutputMode {
                output,
                width,
                height,
                refresh_mhz,
                ..
            } => {
                let Some(o) = self.outputs.iter_mut().find(|o| o.name == output) else {
                    return false;
                };
                let m = ModeRecord {
                    width,
                    height,
                    refresh: refresh_mhz,
                };
                o.current_mode = Some(m);
                o.rect.width = width;
                o.rect.height = height;
                if !o.modes.contains(&m) {
                    o.modes.push(m);
                }
                true
            }
            ContractAction::OutputEnablePowerOn { output, transform } => {
                let Some(o) = self.outputs.iter_mut().find(|o| o.name == output) else {
                    return false;
                };
                o.active = true;
                o.power = true;
                if let Some(deg) = transform {
                    o.transform = match deg {
                        0 => "normal".into(),
                        90 => "90".into(),
                        180 => "180".into(),
                        270 => "270".into(),
                        _ => return false,
                    };
                }
                true
            }
            ContractAction::FocusOutput(out) | ContractAction::MoveWorkspaceToOutput(out) => {
                if !self.outputs.iter().any(|o| o.name == out) {
                    return false;
                }
                self.focused_output = Some(out);
                true
            }
            ContractAction::PocketGrab { output, path } => match output {
                Some(name) => {
                    if !self.outputs.iter().any(|o| o.name == name) {
                        return false;
                    }
                    write_test_png(Path::new(&path), [220, 40, 20, 255])
                }
                None => write_test_png(Path::new(&path), [20, 60, 230, 255]),
            },
            other => {
                let idxs: Vec<usize> = match criteria {
                    Some(c) => self
                        .windows
                        .iter()
                        .enumerate()
                        .filter(|(_, w)| {
                            c.matches(w.con_id, w.pid, w.app_id.as_deref(), w.class.as_deref())
                        })
                        .map(|(i, _)| i)
                        .collect(),
                    None => self
                        .windows
                        .iter()
                        .enumerate()
                        .find(|(_, w)| w.active)
                        .map(|(i, _)| vec![i])
                        .unwrap_or_default(),
                };
                self.apply_action_to_indices(&idxs, &other)
            }
        }
    }
}

struct ReferenceSwayHandle {
    sock: PathBuf,
    state: Arc<Mutex<ReferenceSwayState>>,
    stop: Arc<AtomicBool>,
    worker: Option<JoinHandle<()>>,
    _dir: tempfile::TempDir,
}

impl ReferenceSwayHandle {
    fn spawn() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("sway-ipc.sock");
        let listener = listen_atomic(&sock).unwrap();
        let state = Arc::new(Mutex::new(ReferenceSwayState::new()));
        let stop = Arc::new(AtomicBool::new(false));
        let st_clone = state.clone();
        let stop_clone = stop.clone();
        let sock_clone = sock.clone();
        let worker = std::thread::spawn(move || {
            let mut conns: Vec<IpcConn> = Vec::new();
            while !stop_clone.load(Ordering::SeqCst) {
                let mut pfds = Vec::with_capacity(1 + conns.len());
                pfds.push(libc::pollfd {
                    fd: listener.as_raw_fd(),
                    events: libc::POLLIN,
                    revents: 0,
                });
                for c in &conns {
                    pfds.push(libc::pollfd {
                        fd: c.as_raw_fd(),
                        events: libc::POLLIN,
                        revents: 0,
                    });
                }
                let rc =
                    unsafe { libc::poll(pfds.as_mut_ptr(), pfds.len() as libc::nfds_t, 20) };
                if rc < 0 {
                    let err = std::io::Error::last_os_error();
                    if err.kind() == ErrorKind::Interrupted {
                        continue;
                    }
                    break;
                }
                if (pfds[0].revents & libc::POLLIN) != 0 {
                    loop {
                        match listener.accept() {
                            Ok((stream, _)) => conns.push(IpcConn::new(stream)),
                            Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                            Err(_) => break,
                        }
                    }
                }
                let dirty = {
                    let mut s = st_clone.lock().unwrap();
                    let d = s.outputs_dirty;
                    s.outputs_dirty = false;
                    d
                };
                if dirty {
                    push_output_event_conns(&mut conns);
                }
                let mut idx = 0;
                let mut pfd_pos = 1;
                while idx < conns.len() {
                    let revents = pfds.get(pfd_pos).map_or(0, |p| p.revents);
                    pfd_pos += 1;
                    if revents != 0 {
                        let mut s = st_clone.lock().unwrap();
                        if matches!(serve_conn(&mut *s, &mut conns[idx]), ConnState::Closed) {
                            conns.remove(idx);
                            continue;
                        }
                    }
                    idx += 1;
                }
            }
            drop(listener);
            let _ = std::fs::remove_file(&sock_clone);
        });
        Self {
            sock,
            state,
            stop,
            worker: Some(worker),
            _dir: dir,
        }
    }
}

impl Drop for ReferenceSwayHandle {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(w) = self.worker.take() {
            let _ = w.join();
        }
    }
}

// ---------------------------------------------------------------------------
// Real compiled `pocket-kwin` subprocess handle
// ---------------------------------------------------------------------------

struct PocketKwinHandle {
    child: Child,
    sock: PathBuf,
    ctl: PathBuf,
    _dir: tempfile::TempDir,
}

impl PocketKwinHandle {
    fn spawn() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("sway-ipc.sock");
        let ctl = dir.path().join("fake-ctl.sock");
        let child = Command::new(POCKET_KWIN_BIN)
            .args([
                "--backend",
                "fake",
                "--socket",
                sock.to_str().unwrap(),
                "--fake-ctl",
                ctl.to_str().unwrap(),
            ])
            .stdout(Stdio::null())
            .stderr(Stdio::piped())
            .spawn()
            .expect("spawn pocket-kwin");

        let deadline = Instant::now() + test_clock::timeout(Duration::from_secs(5));
        while Instant::now() < deadline {
            if sock.exists()
                && ctl.exists()
                && ipc::request_at(&sock, GET_VERSION, "", Duration::from_millis(500)).is_ok()
            {
                return Self {
                    child,
                    sock,
                    ctl,
                    _dir: dir,
                };
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        panic!(
            "pocket-kwin did not become ready on {} within timeout",
            sock.display()
        );
    }

    fn ctl(&self, op: Value) -> Value {
        let mut stream = UnixStream::connect(&self.ctl).expect("connect fake-ctl");
        stream
            .set_read_timeout(Some(test_clock::timeout(Duration::from_secs(3))))
            .unwrap();
        stream
            .set_write_timeout(Some(test_clock::timeout(Duration::from_secs(3))))
            .unwrap();
        writeln!(stream, "{op}").unwrap();
        stream.flush().unwrap();
        let mut reader = BufReader::new(stream);
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let v: Value = serde_json::from_str(line.trim()).expect("valid JSON from fake-ctl");
        assert_eq!(v["ok"], true, "fake-ctl op failed: {op} -> {v}");
        v
    }
}

impl Drop for PocketKwinHandle {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

// ---------------------------------------------------------------------------
// Unified cross-WM test harness
// ---------------------------------------------------------------------------

enum WmHarness {
    Sway(ReferenceSwayHandle),
    Kwin(PocketKwinHandle),
}

impl WmHarness {
    fn spawn(target: WmTarget) -> Self {
        match target {
            WmTarget::ReferenceSway => Self::Sway(ReferenceSwayHandle::spawn()),
            WmTarget::PocketKwin => Self::Kwin(PocketKwinHandle::spawn()),
        }
    }

    fn sock(&self) -> &Path {
        match self {
            Self::Sway(h) => &h.sock,
            Self::Kwin(h) => &h.sock,
        }
    }

    fn req(&self, kind: u32, payload: &str) -> Vec<u8> {
        ipc::request_at(
            self.sock(),
            kind,
            payload,
            test_clock::timeout(Duration::from_secs(3)),
        )
        .unwrap_or_else(|e| panic!("IPC kind={kind} payload={payload:?} failed: {e}"))
    }

    #[allow(clippy::too_many_arguments)]
    fn add_window(
        &self,
        uuid: &str,
        app_id: Option<&str>,
        class: Option<&str>,
        title: &str,
        pid: i32,
        active: bool,
        fullscreen: bool,
        output: &str,
    ) {
        match self {
            Self::Sway(h) => {
                h.state.lock().unwrap().add_window(
                    uuid,
                    app_id,
                    class,
                    title,
                    Some(pid),
                    active,
                    fullscreen,
                    Some(output),
                );
            }
            Self::Kwin(h) => {
                h.ctl(json!({
                    "op": "add_window",
                    "uuid": uuid,
                    "app_id": app_id,
                    "class": class,
                    "title": title,
                    "pid": pid,
                    "active": active,
                    "fullscreen": fullscreen,
                    "output": output,
                }));
            }
        }
    }

    fn add_output(&self, name: &str, width: u32, height: u32, refresh: u32) {
        match self {
            Self::Sway(h) => {
                let mut s = h.state.lock().unwrap();
                let mode = ModeRecord {
                    width,
                    height,
                    refresh,
                };
                s.outputs.retain(|o| o.name != name);
                s.outputs.push(OutputRecord {
                    name: name.into(),
                    make: "RefSway".into(),
                    model: "Monitor".into(),
                    active: true,
                    power: true,
                    transform: "normal".into(),
                    scale: 1.0,
                    rect: RectRecord {
                        x: 0,
                        y: 0,
                        width,
                        height,
                    },
                    current_mode: Some(mode),
                    modes: vec![mode],
                });
                s.outputs_dirty = true;
            }
            Self::Kwin(h) => {
                h.ctl(json!({
                    "op": "add_output",
                    "name": name,
                    "width": width,
                    "height": height,
                    "refresh": refresh,
                }));
            }
        }
    }

    fn remove_output(&self, name: &str) {
        match self {
            Self::Sway(h) => {
                let mut s = h.state.lock().unwrap();
                s.outputs.retain(|o| o.name != name);
                s.outputs_dirty = true;
            }
            Self::Kwin(h) => {
                h.ctl(json!({"op": "remove_output", "name": name}));
            }
        }
    }

    fn set_output_power_external(&self, name: &str, power: bool) {
        match self {
            Self::Sway(h) => {
                let mut s = h.state.lock().unwrap();
                if let Some(o) = s.outputs.iter_mut().find(|o| o.name == name) {
                    o.power = power;
                    s.outputs_dirty = true;
                }
            }
            Self::Kwin(h) => {
                h.ctl(json!({"op": "set_output_power", "name": name, "power": power}));
            }
        }
    }

    fn fail_next_power(&self) {
        match self {
            Self::Sway(h) => {
                h.state.lock().unwrap().fail_next_power_on = true;
            }
            Self::Kwin(h) => {
                h.ctl(json!({"op": "fail_next_power", "fail": true}));
            }
        }
    }

    fn window_snap(&self, uuid: &str) -> Option<WinSnap> {
        match self {
            Self::Sway(h) => {
                let s = h.state.lock().unwrap();
                s.windows.iter().find(|w| w.uuid == uuid).map(|w| WinSnap {
                    output: w.output.clone(),
                    fullscreen: w.fullscreen,
                    active: w.active && !w.in_scratchpad,
                    visible: !w.in_scratchpad,
                })
            }
            Self::Kwin(h) => {
                let snap = h.ctl(json!({"op": "snapshot"}));
                let tree: Value = serde_json::from_slice(&self.req(GET_TREE, "")).unwrap();
                snap["windows"]
                    .as_array()?
                    .iter()
                    .find(|w| w["uuid"] == uuid)
                    .map(|w| {
                        let app_id = w["app_id"].as_str();
                        let visible = app_id
                            .and_then(|a| find_tree_node(&tree, &|n| n["app_id"] == a))
                            .and_then(|n| n["visible"].as_bool())
                            .unwrap_or(!w["minimized"].as_bool().unwrap_or(false));
                        WinSnap {
                            output: w["output"].as_str().map(str::to_string),
                            fullscreen: w["fullscreen"].as_bool().unwrap_or(false),
                            active: w["active"].as_bool().unwrap_or(false),
                            visible,
                        }
                    })
            }
        }
    }

    fn wait_tree(&self, pred: impl Fn(&Value) -> bool) -> Value {
        let until = Instant::now() + test_clock::timeout(Duration::from_secs(8));
        loop {
            let tree: Value = serde_json::from_slice(&self.req(GET_TREE, "")).unwrap();
            if pred(&tree) {
                return tree;
            }
            assert!(
                Instant::now() < until,
                "timed out waiting for tree predicate; last tree: {tree}"
            );
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    fn wait_outputs(&self, pred: impl Fn(&[display_out::Output]) -> bool) -> Vec<display_out::Output> {
        let until = Instant::now() + test_clock::timeout(Duration::from_secs(8));
        loop {
            let outs = display_out::parse_outputs(&self.req(GET_OUTPUTS, ""));
            if pred(&outs) {
                return outs;
            }
            assert!(
                Instant::now() < until,
                "timed out waiting for outputs predicate; last outputs: {outs:?}"
            );
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    fn wait_window(&self, uuid: &str, pred: impl Fn(&WinSnap) -> bool) -> WinSnap {
        let until = Instant::now() + test_clock::timeout(Duration::from_secs(8));
        loop {
            if let Some(snap) = self.window_snap(uuid) {
                if pred(&snap) {
                    return snap;
                }
            }
            assert!(
                Instant::now() < until,
                "timed out waiting for window {uuid}; last snap: {:?}",
                self.window_snap(uuid)
            );
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    fn shutdown_cleanly(self) {
        match self {
            Self::Sway(mut h) => {
                let sock = h.sock.clone();
                h.stop.store(true, Ordering::SeqCst);
                if let Some(w) = h.worker.take() {
                    w.join().unwrap();
                }
                assert!(!sock.exists(), "ReferenceSway must remove socket on shutdown");
            }
            Self::Kwin(mut h) => {
                let sock = h.sock.clone();
                let ctl = h.ctl.clone();
                let pid = h.child.id() as libc::pid_t;
                // SAFETY: sending SIGTERM to our own child process.
                unsafe { libc::kill(pid, libc::SIGTERM) };
                let until = Instant::now() + test_clock::timeout(Duration::from_secs(5));
                let status = loop {
                    if let Some(st) = h.child.try_wait().unwrap() {
                        break st;
                    }
                    assert!(
                        Instant::now() < until,
                        "pocket-kwin did not exit after SIGTERM"
                    );
                    std::thread::sleep(Duration::from_millis(15));
                };
                assert!(
                    status.success(),
                    "pocket-kwin must exit 0 on SIGTERM, got {status}"
                );
                assert!(!sock.exists(), "pocket-kwin must remove SWAYSOCK on SIGTERM");
                assert!(!ctl.exists(), "pocket-kwin must remove fake-ctl on SIGTERM");
            }
        }
    }
}

fn find_tree_node<'a>(node: &'a Value, pred: &impl Fn(&Value) -> bool) -> Option<&'a Value> {
    if pred(node) {
        return Some(node);
    }
    for key in ["nodes", "floating_nodes"] {
        if let Some(arr) = node[key].as_array() {
            for child in arr {
                if let Some(found) = find_tree_node(child, pred) {
                    return Some(found);
                }
            }
        }
    }
    None
}

fn read_frame(stream: &mut UnixStream) -> (u32, Vec<u8>) {
    let mut head = [0u8; HEADER_LEN];
    stream.read_exact(&mut head).unwrap();
    assert_eq!(&head[..6], MAGIC);
    let len = u32::from_ne_bytes(head[6..10].try_into().unwrap()) as usize;
    let kind = u32::from_ne_bytes(head[10..14].try_into().unwrap());
    let mut body = vec![0u8; len];
    stream.read_exact(&mut body).unwrap();
    (kind, body)
}

fn read_png_pixel(path: &Path) -> [u8; 4] {
    let decoder = png::Decoder::new(File::open(path).unwrap());
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).unwrap();
    assert_eq!((info.width, info.height), (4, 4));
    [buf[0], buf[1], buf[2], buf[3]]
}

// ---------------------------------------------------------------------------
// Single parametrized dual-contract test suite run identically on both WMs
// ---------------------------------------------------------------------------

fn run_dual_contract_suite(target: WmTarget) {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let _env = EnvGuard::new(&[
        "SWAYSOCK",
        "POCKETUI_SWAY_IPC",
        "POCKETUI_DEVICE",
        "POCKETUI_SECOND_OUTPUT",
        "POCKETUI_DUAL_PANELS",
    ]);

    let wm = WmHarness::spawn(target);
    std::env::set_var("SWAYSOCK", wm.sock());
    std::env::remove_var("POCKETUI_SWAY_IPC");
    std::env::set_var("POCKETUI_DEVICE", "miniv2");
    std::env::remove_var("POCKETUI_SECOND_OUTPUT");
    std::env::remove_var("POCKETUI_DUAL_PANELS");

    // -----------------------------------------------------------------------
    // 1. Window focus, negation rules, pause cycle, and standalone PID/tree IPC
    // -----------------------------------------------------------------------
    let ver: Value = serde_json::from_slice(&wm.req(GET_VERSION, "")).unwrap();
    assert_eq!(ver["major"], 1, "{target:?}: GET_VERSION major");
    assert!(
        ver["human_readable"].as_str().is_some_and(|s| !s.is_empty()),
        "{target:?}: GET_VERSION human_readable"
    );

    wm.add_window(
        "u-ui",
        Some("pocket-ui"),
        None,
        "pocket-ui",
        100,
        true,
        true,
        "DSI-2",
    );
    wm.add_window(
        "u-dolphin",
        None,
        Some("Dolphin"),
        "Dolphin 2409 | Super Mario Sunshine",
        300,
        false,
        false,
        "DSI-2",
    );
    wm.add_window(
        "u-azahar",
        Some("azahar"),
        None,
        "Azahar 2120 | A Link Between Worlds",
        400,
        false,
        false,
        "DSI-2",
    );
    let tree = wm.wait_tree(|t| {
        find_tree_node(t, &|n| n["pid"] == 300).is_some()
            && find_tree_node(t, &|n| n["pid"] == 400).is_some()
    });
    assert_eq!(
        find_tree_node(&tree, &|n| n["pid"] == 300).unwrap()["window_properties"]["class"],
        "Dolphin"
    );
    assert!(find_tree_node(&tree, &|n| n["pid"] == 400).unwrap()["name"]
        .as_str()
        .unwrap()
        .contains(" | "));

    // Standalone [pid=N] focus + kill (Azahar + Dolphin patterns).
    assert!(control::sway_command(
        r#"[app_id="pocket-ui"] fullscreen disable; [pid=400] focus; [pid=400] fullscreen enable"#
    ));
    wm.wait_tree(|t| {
        find_tree_node(t, &|n| n["pid"] == 400 && n["focused"] == true).is_some()
    });
    assert!(control::sway_command("[pid=400] kill; [pid=300] kill"));
    wm.wait_tree(|t| {
        find_tree_node(t, &|n| n["pid"] == 400).is_none()
            && find_tree_node(t, &|n| n["pid"] == 300).is_none()
    });
    control::show_ui();
    wm.wait_tree(|t| {
        find_tree_node(t, &|n| n["app_id"] == "pocket-ui" && n["focused"] == true).is_some()
    });

    // Install two-screen game fullscreen rule (excludes pocket-ui, pocket-ui-second, drastic).
    assert!(control::sway_command(
        r#"for_window [app_id="^(?!(pocket-ui|pocket-ui-second|drastic)$).*"] fullscreen enable, focus; for_window [class=".*"] fullscreen enable, focus"#
    ));

    // New game window gets auto-fullscreen + focus; drastic is excluded.
    wm.add_window(
        "u-drastic",
        Some("drastic"),
        None,
        "DraStic",
        600,
        false,
        false,
        "DSI-2",
    );
    wm.wait_tree(|t| find_tree_node(t, &|n| n["app_id"] == "drastic").is_some());
    assert!(
        !wm.window_snap("u-drastic").unwrap().fullscreen,
        "{target:?}: drastic must stay excluded from two-screen auto-fullscreen"
    );
    assert!(control::sway_command("[pid=600] kill"));
    wm.wait_tree(|t| find_tree_node(t, &|n| n["pid"] == 600).is_none());

    // Also verify single-screen games_open_fullscreen() succeeds cleanly on both WMs.
    control::games_open_fullscreen();

    wm.add_window(
        "u-mgba",
        Some("mgba"),
        None,
        "mGBA",
        500,
        false,
        false,
        "DSI-2",
    );
    wm.wait_tree(|t| {
        find_tree_node(t, &|n| n["app_id"] == "mgba" && n["focused"] == true).is_some()
    });
    let mgba_snap = wm.wait_window("u-mgba", |w| w.fullscreen && w.active);
    assert!(mgba_snap.fullscreen && mgba_snap.active);

    // Pause cycle through real control.rs API: focused_window -> show_ui_over -> show_window -> close_window.
    let mgba_con = control::focused_window(Duration::from_secs(2))
        .expect("focused_window must return mgba con_id");
    control::show_ui_over(mgba_con);
    wm.wait_tree(|t| {
        find_tree_node(t, &|n| n["app_id"] == "pocket-ui" && n["focused"] == true).is_some()
    });
    control::show_window(mgba_con);
    wm.wait_tree(|t| {
        find_tree_node(t, &|n| n["app_id"] == "mgba" && n["focused"] == true).is_some()
    });
    control::close_window(mgba_con);
    wm.wait_tree(|t| find_tree_node(t, &|n| n["app_id"] == "mgba").is_none());

    // Fallback show_ui / show_game without con_id.
    wm.add_window(
        "u-snes",
        Some("snes9x"),
        None,
        "Snes9x",
        550,
        true,
        true,
        "DSI-2",
    );
    wm.wait_tree(|t| {
        find_tree_node(t, &|n| n["app_id"] == "snes9x" && n["focused"] == true).is_some()
    });
    control::show_ui();
    wm.wait_tree(|t| {
        find_tree_node(t, &|n| n["app_id"] == "pocket-ui" && n["focused"] == true).is_some()
    });
    control::show_game();
    wm.wait_tree(|t| {
        find_tree_node(t, &|n| n["app_id"] == "snes9x" && n["focused"] == true).is_some()
    });
    assert!(control::sway_command("[pid=550] kill"));
    wm.wait_tree(|t| find_tree_node(t, &|n| n["pid"] == 550).is_none());
    control::show_ui();
    wm.wait_tree(|t| {
        find_tree_node(t, &|n| n["app_id"] == "pocket-ui" && n["focused"] == true).is_some()
    });

    // -----------------------------------------------------------------------
    // 2. Dual-screen placement, no_focus, and Controller activation guard
    // -----------------------------------------------------------------------
    assert!(
        Controller::start(|_| panic!("single-screen profile without opt-in must not start"))
            .is_none(),
        "{target:?}: single-screen profile must stay inactive without opt-in"
    );

    std::env::set_var("POCKETUI_SECOND_OUTPUT", "DSI-1");
    let (events_tx, events_rx) = mpsc::channel();
    let mut ctrl = Controller::start(move |ev| events_tx.send(ev).is_ok())
        .expect("Controller must start with POCKETUI_SECOND_OUTPUT");
    ctrl.set_power(Power::Lit);
    assert_eq!(
        events_rx
            .recv_timeout(test_clock::timeout(Duration::from_secs(5)))
            .unwrap(),
        Some(("DSI-2".into(), "DSI-1".into())),
        "{target:?}: Controller must discover (top=DSI-2, bottom=DSI-1)"
    );
    wm.wait_outputs(|outs| outs.iter().any(|o| o.name == "DSI-1" && o.power));

    // Map pocket-ui-second on the WRONG output (DSI-2) with active=true, fullscreen=false.
    // The installed rule_cmd must move it to DSI-1, enable fullscreen, and enforce no_focus so
    // pocket-ui keeps focus on DSI-2.
    wm.add_window(
        "u-sec",
        Some("pocket-ui-second"),
        None,
        "pocket-ui game info",
        100,
        true,
        false,
        "DSI-2",
    );
    let sec = wm.wait_window("u-sec", |w| {
        w.output.as_deref() == Some("DSI-1") && w.fullscreen && !w.active && w.visible
    });
    assert_eq!(sec.output.as_deref(), Some("DSI-1"));
    assert!(sec.fullscreen && !sec.active && sec.visible);
    wm.wait_tree(|t| {
        find_tree_node(t, &|n| n["app_id"] == "pocket-ui" && n["focused"] == true).is_some()
    });

    // -----------------------------------------------------------------------
    // 3. Dual-screen Power state machine: Lit -> Off -> Lit -> Emulator -> Lit + coalescing
    // -----------------------------------------------------------------------
    ctrl.set_power(Power::Off);
    wm.wait_outputs(|outs| {
        outs.iter().any(|o| o.name == "DSI-1" && !o.power)
            && outs.iter().any(|o| o.name == "DSI-2" && o.power)
    });

    ctrl.set_power(Power::Lit);
    wm.wait_outputs(|outs| outs.iter().any(|o| o.name == "DSI-1" && o.power));
    wm.wait_window("u-sec", |w| w.visible && !w.active);

    ctrl.set_power(Power::Emulator);
    wm.wait_window("u-sec", |w| !w.visible);
    // Repeated `move scratchpad` while already hidden must be idempotent (never toggle visible!).
    assert!(control::sway_command(
        r#"[app_id="pocket-ui-second"] move scratchpad"#
    ));
    assert!(
        !wm.window_snap("u-sec").unwrap().visible,
        "{target:?}: repeated move scratchpad must stay hidden"
    );

    ctrl.set_power(Power::Lit);
    wm.wait_window("u-sec", |w| w.visible && !w.active);
    wm.wait_tree(|t| {
        find_tree_node(t, &|n| n["app_id"] == "pocket-ui" && n["focused"] == true).is_some()
    });

    // Coalescing rapid Off -> Lit settles on Lit.
    ctrl.set_power(Power::Off);
    ctrl.set_power(Power::Lit);
    wm.wait_outputs(|outs| outs.iter().any(|o| o.name == "DSI-1" && o.power));
    wm.wait_window("u-sec", |w| w.visible);

    // -----------------------------------------------------------------------
    // 4. Failure, external relight, output-loss & reconnect resilience
    // -----------------------------------------------------------------------
    ctrl.set_power(Power::Off);
    wm.wait_outputs(|outs| outs.iter().any(|o| o.name == "DSI-1" && !o.power));

    // External relight while Off -> Controller turns DSI-1 back off.
    wm.set_output_power_external("DSI-1", true);
    wm.wait_outputs(|outs| outs.iter().any(|o| o.name == "DSI-1" && !o.power));

    // Output loss while Off -> emits None and does NOT relight DSI-1.
    wm.remove_output("DSI-1");
    assert_eq!(
        events_rx
            .recv_timeout(test_clock::timeout(Duration::from_secs(6)))
            .unwrap(),
        None,
        "{target:?}: losing DSI-1 must notify Controller to release second window"
    );

    // Reconnect -> emits Some(("DSI-2", "DSI-1")), no rule duplication.
    wm.add_output("DSI-1", 1024, 768, 60000);
    assert_eq!(
        events_rx
            .recv_timeout(test_clock::timeout(Duration::from_secs(6)))
            .unwrap(),
        Some(("DSI-2".into(), "DSI-1".into())),
        "{target:?}: reconnecting DSI-1 must re-announce pair"
    );
    if let WmHarness::Sway(ref h) = wm {
        assert_eq!(
            h.state.lock().unwrap().rule_install_count,
            1,
            "Controller must not re-install duplicate placement rules after reconnect"
        );
    }

    // Partial failure on Lit -> Emulator -> Lit (no toggle-desync!).
    ctrl.set_power(Power::Lit);
    wm.wait_outputs(|outs| outs.iter().any(|o| o.name == "DSI-1" && o.power));
    wm.wait_window("u-sec", |w| w.visible);
    wm.fail_next_power();
    ctrl.set_power(Power::Emulator);
    wm.wait_window("u-sec", |w| !w.visible);
    ctrl.set_power(Power::Lit);
    wm.wait_window("u-sec", |w| w.visible && !w.active);

    // Reverse partial failure on Emulator -> Lit -> Emulator.
    ctrl.set_power(Power::Emulator);
    wm.wait_window("u-sec", |w| !w.visible);
    wm.fail_next_power();
    ctrl.set_power(Power::Lit);
    wm.wait_window("u-sec", |w| w.visible);
    ctrl.set_power(Power::Emulator);
    wm.wait_window("u-sec", |w| !w.visible);

    // Controller::drop restores Power::Lit on DSI-1 and never darkens DSI-2.
    ctrl.set_power(Power::Off);
    wm.wait_outputs(|outs| outs.iter().any(|o| o.name == "DSI-1" && !o.power));
    drop(ctrl);
    let outs_after_drop = wm.wait_outputs(|outs| {
        outs.iter().any(|o| o.name == "DSI-1" && o.power)
            && outs.iter().any(|o| o.name == "DSI-2" && o.power)
    });
    assert!(outs_after_drop.iter().all(|o| o.power));
    wm.wait_window("u-sec", |w| w.visible);

    // -----------------------------------------------------------------------
    // 5. TV-Out / Hotplug (`SUBSCRIBE ["output"]` -> `EVENT_OUTPUT`, mode, transform)
    // -----------------------------------------------------------------------
    let mut sub = UnixStream::connect(wm.sock()).unwrap();
    sub.set_read_timeout(Some(test_clock::timeout(Duration::from_secs(4))))
        .unwrap();
    sub.write_all(&encode_frame(SUBSCRIBE, br#"["output"]"#))
        .unwrap();
    let (rk, rb) = read_frame(&mut sub);
    assert_eq!(rk, SUBSCRIBE);
    assert_eq!(serde_json::from_slice::<Value>(&rb).unwrap()["success"], true);

    wm.add_output("DP-1", 1920, 1080, 60000);
    let (evk, evb) = read_frame(&mut sub);
    assert_eq!(evk, EVENT_OUTPUT, "{target:?}: hotplug must emit EVENT_OUTPUT");
    assert_eq!(evb, OUTPUT_EVENT_PAYLOAD);
    let outs = display_out::parse_outputs(&wm.req(GET_OUTPUTS, ""));
    assert!(outs.iter().any(|o| o.name == "DP-1"));

    assert!(control::sway_command("output DP-1 mode 1920x1080@60.000Hz"));
    assert!(control::sway_command("move workspace to output DP-1"));
    assert_eq!(
        display_out::focused_output(&wm.req(GET_WORKSPACES, "")).as_deref(),
        Some("DP-1")
    );
    assert!(control::sway_command("output DSI-2 power off"));
    let outs = display_out::parse_outputs(&wm.req(GET_OUTPUTS, ""));
    assert!(!outs.iter().find(|o| o.name == "DSI-2").unwrap().power);

    wm.remove_output("DP-1");
    let (evk2, _) = read_frame(&mut sub);
    assert_eq!(evk2, EVENT_OUTPUT, "{target:?}: unplug must emit EVENT_OUTPUT");
    drop(sub);

    assert!(control::sway_command("output DSI-2 enable power on transform 90"));
    let outs_json: Value = serde_json::from_slice(&wm.req(GET_OUTPUTS, "")).unwrap();
    let dsi2 = outs_json
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["name"] == "DSI-2")
        .unwrap();
    assert_eq!(dsi2["active"], true);
    assert_eq!(dsi2["power"], true);
    assert_eq!(dsi2["transform"], "90");

    // -----------------------------------------------------------------------
    // 6. DPMS & sleep/recovery commands (`output * power off|on`, named power on)
    // -----------------------------------------------------------------------
    assert!(control::sway_command("output * power off"));
    let outs = display_out::parse_outputs(&wm.req(GET_OUTPUTS, ""));
    assert!(outs.iter().all(|o| !o.power), "{target:?}: output * power off");

    assert!(control::sway_command("output * power on"));
    let outs = display_out::parse_outputs(&wm.req(GET_OUTPUTS, ""));
    assert!(outs.iter().all(|o| o.power), "{target:?}: output * power on");

    assert!(control::sway_command("output DSI-2 power on"));
    assert!(control::sway_command("output DSI-1 power on"));
    let outs = display_out::parse_outputs(&wm.req(GET_OUTPUTS, ""));
    assert!(outs.iter().all(|o| o.power));

    // Also verify second_screen::rule_cmd dedup explicitly through IPC.
    let rule = second_screen::rule_cmd("DSI-1");
    assert!(ipc::all_succeeded(&wm.req(RUN_COMMAND, &rule)));
    assert!(ipc::all_succeeded(&wm.req(RUN_COMMAND, &rule)));

    // -----------------------------------------------------------------------
    // 7. Screenshots (`pocket_grab` named output, active window, invalid output)
    // -----------------------------------------------------------------------
    let shot_dir = tempfile::tempdir().unwrap();
    let top_png = shot_dir.path().join("top.png");
    let full_png = shot_dir.path().join("full.png");
    let bad_png = shot_dir.path().join("bad.png");

    assert!(control::sway_command(&format!(
        "pocket_grab -o DSI-2 {}",
        top_png.display()
    )));
    assert!(control::sway_command(&format!(
        "pocket_grab {}",
        full_png.display()
    )));
    assert!(!control::sway_command(&format!(
        "pocket_grab -o NO-SUCH-OUT {}",
        bad_png.display()
    )));
    assert!(!bad_png.exists(), "{target:?}: failed grab must not create a file");
    assert_eq!(
        read_png_pixel(&top_png),
        [220, 40, 20, 255],
        "{target:?}: named-output screenshot must preserve red/blue channels"
    );
    assert_eq!(
        read_png_pixel(&full_png),
        [20, 60, 230, 255],
        "{target:?}: active-window screenshot must preserve red/blue channels"
    );

    // -----------------------------------------------------------------------
    // 8. Clean teardown (SIGTERM exit 0 + socket cleanup)
    // -----------------------------------------------------------------------
    wm.shutdown_cleanly();
}

#[test]
fn dual_contract_reference_sway() {
    run_dual_contract_suite(WmTarget::ReferenceSway);
}

#[test]
fn dual_contract_pocket_kwin() {
    run_dual_contract_suite(WmTarget::PocketKwin);
}
