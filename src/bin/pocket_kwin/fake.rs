//! Deterministic in-memory KWin backend for unit tests and `--backend fake` integration tests.
//!
//! Optionally exposes a local Unix control socket (`--fake-ctl <path>`) accepting newline-delimited
//! JSON operations so integration tests running the compiled `pocket-kwin` binary can inject live
//! window mappings, output hotplugs, external power changes, and failure faults deterministically.

use std::collections::HashSet;
use std::io::{self, BufRead, BufReader, ErrorKind, Write};
use std::os::fd::{AsRawFd, RawFd};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

use pocket_ui::sway_ipc_server::listen_atomic;
use pocket_ui::wm_contract::{ModeRecord, OutputRecord, OutputTarget, RectRecord};
use serde_json::{json, Value};

use crate::backend::{BackendWindow, KwinBackend};
use crate::dbus_shot::{
    decode_qimage_to_rgba, write_png_atomic, QIMAGE_FORMAT_ARGB32, QIMAGE_FORMAT_RGBA8888,
};

pub struct FakeBackend {
    windows: Vec<BackendWindow>,
    outputs: Vec<OutputRecord>,
    focused_output: Option<String>,
    no_focus_uuids: HashSet<String>,
    fail_next_power: bool,
    outputs_dirty: bool,
    action_log: Vec<String>,
    ctl_listener: Option<UnixListener>,
    ctl_path: Option<PathBuf>,
}

impl FakeBackend {
    /// Creates a fake backend with two default active outputs (`DSI-2` and `DSI-1`) and an
    /// optional control Unix socket for external test orchestration.
    pub fn new(ctl_path: Option<PathBuf>) -> io::Result<Self> {
        let ctl_listener = match &ctl_path {
            Some(path) => Some(listen_atomic(path)?),
            None => None,
        };
        let outputs = vec![
            OutputRecord {
                name: "DSI-2".into(),
                make: "Fake".into(),
                model: "Top".into(),
                active: true,
                power: true,
                transform: "normal".into(),
                scale: 1.0,
                rect: RectRecord { x: 0, y: 0, width: 1024, height: 768 },
                current_mode: Some(ModeRecord { width: 1024, height: 768, refresh: 60000 }),
                modes: vec![ModeRecord { width: 1024, height: 768, refresh: 60000 }],
            },
            OutputRecord {
                name: "DSI-1".into(),
                make: "Fake".into(),
                model: "Bottom".into(),
                active: true,
                power: true,
                transform: "normal".into(),
                scale: 1.0,
                rect: RectRecord { x: 0, y: 768, width: 1024, height: 768 },
                current_mode: Some(ModeRecord { width: 1024, height: 768, refresh: 60000 }),
                modes: vec![ModeRecord { width: 1024, height: 768, refresh: 60000 }],
            },
        ];
        Ok(Self {
            windows: Vec::new(),
            outputs,
            focused_output: Some("DSI-2".into()),
            no_focus_uuids: HashSet::new(),
            fail_next_power: false,
            outputs_dirty: false,
            action_log: Vec::new(),
            ctl_listener,
            ctl_path,
        })
    }

    #[cfg(test)]
    pub fn with_outputs(outputs: Vec<OutputRecord>) -> Self {
        let focused_output = outputs.first().map(|o| o.name.clone());
        Self {
            windows: Vec::new(),
            outputs,
            focused_output,
            no_focus_uuids: HashSet::new(),
            fail_next_power: false,
            outputs_dirty: false,
            action_log: Vec::new(),
            ctl_listener: None,
            ctl_path: None,
        }
    }

    pub fn add_window(&mut self, win: BackendWindow) {
        if win.active {
            for existing in &mut self.windows {
                existing.active = false;
            }
        }
        self.windows.retain(|w| w.uuid != win.uuid);
        self.windows.push(win);
    }

    fn handle_ctl_stream(&mut self, stream: UnixStream) {
        let _ = stream.set_nonblocking(false);
        let _ = stream.set_read_timeout(Some(std::time::Duration::from_secs(2)));
        let _ = stream.set_write_timeout(Some(std::time::Duration::from_secs(2)));
        let Ok(mut writer) = stream.try_clone() else {
            return;
        };
        let reader = BufReader::new(stream);
        for line in reader.lines() {
            let Ok(line) = line else { break };
            let trimmed = line.trim();
            if trimmed.is_empty() {
                continue;
            }
            let reply = self.apply_ctl_json(trimmed);
            let _ = writeln!(writer, "{reply}");
            let _ = writer.flush();
        }
    }

    fn apply_ctl_json(&mut self, raw: &str) -> Value {
        let Ok(v) = serde_json::from_str::<Value>(raw) else {
            return json!({"ok": false, "error": "invalid json"});
        };
        let Some(op) = v["op"].as_str() else {
            return json!({"ok": false, "error": "missing op"});
        };
        match op {
            "clear_outputs" => {
                self.outputs.clear();
                self.outputs_dirty = true;
                json!({"ok": true})
            }
            "add_output" => {
                let Some(name) = v["name"].as_str() else {
                    return json!({"ok": false, "error": "missing name"});
                };
                let width = v["width"].as_u64().unwrap_or(1920) as u32;
                let height = v["height"].as_u64().unwrap_or(1080) as u32;
                let refresh = v["refresh"].as_u64().unwrap_or(60000) as u32;
                let power = v["power"].as_bool().unwrap_or(true);
                let active = v["active"].as_bool().unwrap_or(true);
                let x = v["x"].as_i64().unwrap_or(0) as i32;
                let y = v["y"].as_i64().unwrap_or(0) as i32;
                let mode = ModeRecord { width, height, refresh };
                self.outputs.retain(|o| o.name != name);
                self.outputs.push(OutputRecord {
                    name: name.to_string(),
                    make: v["make"].as_str().unwrap_or("Fake").into(),
                    model: v["model"].as_str().unwrap_or("Monitor").into(),
                    active,
                    power,
                    transform: v["transform"].as_str().unwrap_or("normal").into(),
                    scale: v["scale"].as_f64().unwrap_or(1.0),
                    rect: RectRecord { x, y, width, height },
                    current_mode: Some(mode),
                    modes: vec![mode],
                });
                if self.focused_output.is_none() {
                    self.focused_output = Some(name.to_string());
                }
                self.outputs_dirty = true;
                json!({"ok": true})
            }
            "remove_output" => {
                let Some(name) = v["name"].as_str() else {
                    return json!({"ok": false, "error": "missing name"});
                };
                let before = self.outputs.len();
                self.outputs.retain(|o| o.name != name);
                if self.outputs.len() != before {
                    self.outputs_dirty = true;
                }
                json!({"ok": true})
            }
            "set_output_power" => {
                let Some(name) = v["name"].as_str() else {
                    return json!({"ok": false, "error": "missing name"});
                };
                let power = v["power"].as_bool().unwrap_or(true);
                if let Some(out) = self.outputs.iter_mut().find(|o| o.name == name) {
                    out.power = power;
                    self.outputs_dirty = true;
                    json!({"ok": true})
                } else {
                    json!({"ok": false, "error": "unknown output"})
                }
            }
            "fail_next_power" => {
                self.fail_next_power = v["fail"].as_bool().unwrap_or(true);
                json!({"ok": true})
            }
            "add_window" => {
                let Some(uuid) = v["uuid"].as_str() else {
                    return json!({"ok": false, "error": "missing uuid"});
                };
                let win = BackendWindow {
                    uuid: uuid.to_string(),
                    app_id: v["app_id"].as_str().map(str::to_string),
                    class: v["class"].as_str().map(str::to_string),
                    title: v["title"].as_str().unwrap_or("").to_string(),
                    pid: v["pid"].as_i64().map(|p| p as i32),
                    active: v["active"].as_bool().unwrap_or(false),
                    fullscreen: v["fullscreen"].as_bool().unwrap_or(false),
                    minimized: v["minimized"].as_bool().unwrap_or(false),
                    keep_below: v["keep_below"].as_bool().unwrap_or(false),
                    output: v["output"].as_str().map(str::to_string),
                };
                self.add_window(win);
                json!({"ok": true})
            }
            "remove_window" => {
                let Some(uuid) = v["uuid"].as_str() else {
                    return json!({"ok": false, "error": "missing uuid"});
                };
                self.windows.retain(|w| w.uuid != uuid);
                self.no_focus_uuids.remove(uuid);
                json!({"ok": true})
            }
            "activate_window" => {
                let Some(uuid) = v["uuid"].as_str() else {
                    return json!({"ok": false, "error": "missing uuid"});
                };
                if self.windows.iter().any(|w| w.uuid == uuid) {
                    for w in &mut self.windows {
                        w.active = w.uuid == uuid;
                    }
                    json!({"ok": true})
                } else {
                    json!({"ok": false, "error": "unknown window"})
                }
            }
            "snapshot" => {
                let wins: Vec<Value> = self
                    .windows
                    .iter()
                    .map(|w| {
                        json!({
                            "uuid": w.uuid,
                            "app_id": w.app_id,
                            "class": w.class,
                            "title": w.title,
                            "pid": w.pid,
                            "active": w.active,
                            "fullscreen": w.fullscreen,
                            "minimized": w.minimized,
                            "keep_below": w.keep_below,
                            "output": w.output,
                        })
                    })
                    .collect();
                let mut no_focus: Vec<&String> = self.no_focus_uuids.iter().collect();
                no_focus.sort();
                json!({
                    "ok": true,
                    "focused_output": self.focused_output,
                    "windows": wins,
                    "no_focus_uuids": no_focus,
                    "action_log": self.action_log,
                })
            }
            _ => json!({"ok": false, "error": "unknown op"}),
        }
    }
}

impl KwinBackend for FakeBackend {
    fn name(&self) -> &'static str {
        "fake"
    }

    fn event_fd(&self) -> Option<RawFd> {
        self.ctl_listener.as_ref().map(|l| l.as_raw_fd())
    }

    fn poll_events(&mut self) -> io::Result<bool> {
        // Drain any pending control connections.
        let mut accepted = Vec::new();
        if let Some(listener) = &self.ctl_listener {
            loop {
                match listener.accept() {
                    Ok((stream, _)) => accepted.push(stream),
                    Err(e) if e.kind() == ErrorKind::WouldBlock => break,
                    Err(e) => return Err(e),
                }
            }
        }
        for stream in accepted {
            self.handle_ctl_stream(stream);
        }
        let dirty = self.outputs_dirty;
        self.outputs_dirty = false;
        Ok(dirty)
    }

    fn windows(&self) -> &[BackendWindow] {
        &self.windows
    }

    fn outputs(&self) -> &[OutputRecord] {
        &self.outputs
    }

    fn focused_output(&self) -> Option<String> {
        self.focused_output.clone()
    }

    fn focus_window(&mut self, uuid: &str) -> bool {
        let Some(pos) = self.windows.iter().position(|w| w.uuid == uuid) else {
            return false;
        };
        for (i, w) in self.windows.iter_mut().enumerate() {
            w.active = i == pos;
        }
        self.windows[pos].minimized = false;
        self.windows[pos].keep_below = false;
        if let Some(out) = self.windows[pos].output.clone() {
            self.focused_output = Some(out);
        }
        self.action_log.push(format!("focus:{uuid}"));
        true
    }

    fn set_fullscreen(&mut self, uuid: &str, enable: bool) -> bool {
        let Some(w) = self.windows.iter_mut().find(|w| w.uuid == uuid) else {
            return false;
        };
        w.fullscreen = enable;
        self.action_log.push(format!("fullscreen:{uuid}:{enable}"));
        true
    }

    fn close_window(&mut self, uuid: &str) -> bool {
        let before = self.windows.len();
        self.windows.retain(|w| w.uuid != uuid);
        self.no_focus_uuids.remove(uuid);
        self.action_log.push(format!("close:{uuid}"));
        self.windows.len() != before
    }

    fn move_window_to_output(&mut self, uuid: &str, output_name: &str) -> bool {
        if !self.outputs.iter().any(|o| o.name == output_name) {
            return false;
        }
        let Some(w) = self.windows.iter_mut().find(|w| w.uuid == uuid) else {
            return false;
        };
        w.output = Some(output_name.to_string());
        self.action_log.push(format!("move:{uuid}:{output_name}"));
        true
    }

    fn set_window_hidden(&mut self, uuid: &str, hidden: bool) -> bool {
        let Some(w) = self.windows.iter_mut().find(|w| w.uuid == uuid) else {
            return false;
        };
        w.minimized = hidden;
        w.keep_below = hidden;
        if hidden {
            w.active = false;
        }
        self.action_log.push(format!("hidden:{uuid}:{hidden}"));
        true
    }

    fn set_no_focus(&mut self, uuid: &str) -> bool {
        self.no_focus_uuids.insert(uuid.to_string());
        self.action_log.push(format!("no_focus:{uuid}"));
        true
    }

    fn set_output_power(&mut self, target: &OutputTarget, on: bool) -> bool {
        if self.fail_next_power {
            self.fail_next_power = false;
            self.action_log.push(format!("power_fail:{target:?}:{on}"));
            return false;
        }
        match target {
            OutputTarget::All => {
                for out in &mut self.outputs {
                    out.power = on;
                }
                self.action_log.push(format!("power:*:{on}"));
                true
            }
            OutputTarget::Named(name) => {
                let Some(out) = self.outputs.iter_mut().find(|o| o.name == *name) else {
                    return false;
                };
                out.power = on;
                self.action_log.push(format!("power:{name}:{on}"));
                true
            }
        }
    }

    fn set_output_mode(
        &mut self,
        output: &str,
        width: u32,
        height: u32,
        refresh_mhz: u32,
        custom: bool,
    ) -> bool {
        let Some(out) = self.outputs.iter_mut().find(|o| o.name == output) else {
            return false;
        };
        let mode = ModeRecord {
            width,
            height,
            refresh: refresh_mhz,
        };
        out.current_mode = Some(mode);
        out.rect.width = width;
        out.rect.height = height;
        if !out.modes.contains(&mode) {
            out.modes.push(mode);
        }
        self.action_log
            .push(format!("mode:{output}:{width}x{height}@{refresh_mhz}:custom={custom}"));
        true
    }

    fn enable_output(&mut self, output: &str, transform: Option<u32>) -> bool {
        let Some(out) = self.outputs.iter_mut().find(|o| o.name == output) else {
            return false;
        };
        out.active = true;
        out.power = true;
        if let Some(deg) = transform {
            out.transform = match deg {
                0 => "normal".into(),
                90 => "90".into(),
                180 => "180".into(),
                270 => "270".into(),
                _ => return false,
            };
        }
        self.action_log
            .push(format!("enable:{output}:transform={transform:?}"));
        true
    }

    fn focus_output(&mut self, output: &str) -> bool {
        if !self.outputs.iter().any(|o| o.name == output) {
            return false;
        }
        self.focused_output = Some(output.to_string());
        self.action_log.push(format!("focus_output:{output}"));
        true
    }

    fn grab_screenshot(&mut self, output: Option<&str>, path: &Path) -> bool {
        // Produce a deterministic 4x4 synthetic screenshot through the exact QImage decoder and
        // atomic PNG writer used by ScreenShot2 so channel ordering and atomic writes are verified.
        let (width, height) = (4u32, 4u32);
        let (format, raw_pixel): (u32, [u8; 4]) = match output {
            Some(name) => {
                if !self.outputs.iter().any(|o| o.name == name) {
                    return false;
                }
                // Exercise Format_ARGB32 (BGRA -> RGBA swap) for named outputs: pure red (R=220, G=40, B=20).
                (QIMAGE_FORMAT_ARGB32, [20, 40, 220, 255])
            }
            None => {
                // Exercise Format_RGBA8888 (direct RGBA) for active window: pure blue (R=20, G=60, B=230).
                (QIMAGE_FORMAT_RGBA8888, [20, 60, 230, 255])
            }
        };
        let mut raw = Vec::with_capacity((width * height * 4) as usize);
        for _ in 0..(width * height) {
            raw.extend_from_slice(&raw_pixel);
        }
        let Ok(rgba) = decode_qimage_to_rgba(&raw, width, height, width * 4, format) else {
            return false;
        };
        if write_png_atomic(path, width, height, &rgba).is_err() {
            return false;
        }
        self.action_log
            .push(format!("grab:{}:{}", output.unwrap_or("*"), path.display()));
        true
    }

    fn shutdown(&mut self) {
        self.ctl_listener = None;
        if let Some(path) = self.ctl_path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}
