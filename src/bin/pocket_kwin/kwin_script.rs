//! Backend B: Unprivileged KDE Plasma 6 Desktop backend for `pocket-kwin`.
//!
//! Uses:
//! - Session D-Bus `org.kde.KWin /Scripting` to load our embedded `kwin_bridge.js` under a fixed
//!   plugin name (`pocket-ui-kwin-bridge`), communicating over a private bus name
//!   `xyz.pocketui.KwinBridge.p<pid>` with sub-millisecond long-poll command delivery.
//! - `kscreen-doctor` (invoked strictly with validated argument vectors, never via `sh -c`) for
//!   output geometry, modes, rotation transforms, and DPMS / output power.
//! - `org.kde.KWin.ScreenShot2` (`dbus_shot`) for `pocket_grab`.

use std::collections::{HashMap, VecDeque};
use std::fs::OpenOptions;
use std::io::{self, ErrorKind, Write};
use std::os::fd::RawFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{Duration, Instant};

use pocket_ui::wm_contract::{valid_output_name, ModeRecord, OutputRecord, OutputTarget, RectRecord};
use serde_json::{json, Value};

use crate::backend::{BackendWindow, KwinBackend};
use crate::dbus_shot::{
    self, marshal_string, DbusConn, DbusMessage, DbusReader, MSG_METHOD_CALL,
};

pub const PLUGIN_NAME: &str = "pocket-ui-kwin-bridge";
const BRIDGE_OBJ_PATH: &str = "/Bridge";
const BRIDGE_IFACE: &str = "xyz.pocketui.KwinBridge";
const HEARTBEAT_INTERVAL: Duration = Duration::from_secs(10);
const KWIN_BRIDGE_JS_TEMPLATE: &str = include_str!("kwin_bridge.js");

struct PendingPoll {
    sender: String,
    serial: u32,
    received_at: Instant,
}

/// Unprivileged KDE Plasma 6 Desktop backend.
pub struct KwinScriptBackend {
    dbus: DbusConn,
    script_path: PathBuf,
    kscreen_bin: PathBuf,
    windows: Vec<BackendWindow>,
    outputs: Vec<OutputRecord>,
    mode_ids: HashMap<String, Vec<(String, ModeRecord)>>,
    focused_output: Option<String>,
    pending_poll: Option<PendingPoll>,
    outbound_cmds: VecDeque<String>,
    outputs_dirty: bool,
    unloaded: bool,
}

impl KwinScriptBackend {
    pub fn connect() -> io::Result<Self> {
        let mut dbus = DbusConn::connect_session()?;
        let bus_name = format!("xyz.pocketui.KwinBridge.p{}", std::process::id());
        dbus.request_name(&bus_name)?;

        let js_source = render_kwin_bridge_js(&bus_name)?;
        let script_path = write_private_script(&js_source)?;

        // Unload any stale script left behind by an earlier hard crash before loading cleanly.
        let _ = unload_kwin_script(&mut dbus, PLUGIN_NAME);
        let load_res = load_and_start_kwin_script(&mut dbus, &script_path, PLUGIN_NAME);
        if let Err(e) = load_res {
            let _ = std::fs::remove_file(&script_path);
            return Err(e);
        }

        let kscreen_bin = PathBuf::from(
            std::env::var("POCKETUI_KSCREEN_DOCTOR").unwrap_or_else(|_| "kscreen-doctor".into()),
        );
        let (outputs, mode_ids) = query_kscreen_outputs(&kscreen_bin).unwrap_or_default();
        let focused_output = outputs.iter().find(|o| o.active).map(|o| o.name.clone());

        dbus.set_nonblocking(true)?;

        let mut backend = Self {
            dbus,
            script_path,
            kscreen_bin,
            windows: Vec::new(),
            outputs,
            mode_ids,
            focused_output,
            pending_poll: None,
            outbound_cmds: VecDeque::new(),
            outputs_dirty: false,
            unloaded: false,
        };

        // Drain initial state push briefly if KWin already sent it.
        let _ = backend.poll_events();
        Ok(backend)
    }

    fn queue_js_command(&mut self, cmd: Value) -> bool {
        let payload = cmd.to_string();
        if let Some(poll) = self.pending_poll.take() {
            let mut body = Vec::new();
            marshal_string(&mut body, &payload);
            let _ = self.dbus.set_nonblocking(false);
            let ok = self
                .dbus
                .send_method_return(&poll.sender, poll.serial, "s", &body)
                .is_ok();
            let _ = self.dbus.set_nonblocking(true);
            return ok;
        }
        self.outbound_cmds.push_back(payload);
        true
    }

    fn handle_dbus_message(&mut self, msg: DbusMessage) {
        if msg.msg_type != MSG_METHOD_CALL {
            return;
        }
        let Some(sender) = msg.sender.clone() else {
            return;
        };
        let member = msg.member.as_deref().unwrap_or("");
        if msg.path.as_deref() != Some(BRIDGE_OBJ_PATH)
            || msg.interface.as_deref() != Some(BRIDGE_IFACE)
        {
            let _ = self.dbus.set_nonblocking(false);
            let _ = self.dbus.send_error(
                &sender,
                msg.serial,
                "org.freedesktop.DBus.Error.UnknownMethod",
            );
            let _ = self.dbus.set_nonblocking(true);
            return;
        }

        match member {
            "UpdateState" => {
                let mut reader = DbusReader::new(&msg.body, msg.little_endian);
                if let Ok(json_str) = reader.read_string() {
                    self.apply_window_state_json(&json_str);
                }
                let _ = self.dbus.set_nonblocking(false);
                let _ = self.dbus.send_method_return(&sender, msg.serial, "", &[]);
                let _ = self.dbus.set_nonblocking(true);
            }
            "OutputsChanged" => {
                if let Ok((outs, modes)) = query_kscreen_outputs(&self.kscreen_bin) {
                    self.outputs = outs;
                    self.mode_ids = modes;
                    self.outputs_dirty = true;
                }
                let _ = self.dbus.set_nonblocking(false);
                let _ = self.dbus.send_method_return(&sender, msg.serial, "", &[]);
                let _ = self.dbus.set_nonblocking(true);
            }
            "NextCommand" => {
                if let Some(cmd_json) = self.outbound_cmds.pop_front() {
                    let mut body = Vec::new();
                    marshal_string(&mut body, &cmd_json);
                    let _ = self.dbus.set_nonblocking(false);
                    let _ = self
                        .dbus
                        .send_method_return(&sender, msg.serial, "s", &body);
                    let _ = self.dbus.set_nonblocking(true);
                } else {
                    self.pending_poll = Some(PendingPoll {
                        sender,
                        serial: msg.serial,
                        received_at: Instant::now(),
                    });
                }
            }
            _ => {
                let _ = self.dbus.set_nonblocking(false);
                let _ = self.dbus.send_error(
                    &sender,
                    msg.serial,
                    "org.freedesktop.DBus.Error.UnknownMethod",
                );
                let _ = self.dbus.set_nonblocking(true);
            }
        }
    }

    fn apply_window_state_json(&mut self, raw: &str) {
        let Ok(v) = serde_json::from_str::<Value>(raw) else {
            return;
        };
        if let Some(out) = v["focused_output"].as_str().filter(|s| !s.is_empty()) {
            if self.outputs.iter().any(|o| o.name == out) {
                self.focused_output = Some(out.to_string());
            }
        }
        let Some(arr) = v["windows"].as_array() else {
            return;
        };
        let mut parsed = Vec::with_capacity(arr.len());
        for item in arr {
            let Some(uuid) = item["uuid"].as_str().filter(|s| !s.is_empty()) else {
                continue;
            };
            let app_id = item["app_id"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let class = item["class"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            let pid = item["pid"]
                .as_i64()
                .filter(|&p| p > 0)
                .map(|p| p as i32);
            let output = item["output"]
                .as_str()
                .filter(|s| !s.is_empty())
                .map(str::to_string);
            parsed.push(BackendWindow {
                uuid: uuid.to_string(),
                app_id,
                class,
                title: item["title"].as_str().unwrap_or("").to_string(),
                pid,
                active: item["active"].as_bool().unwrap_or(false),
                fullscreen: item["fullscreen"].as_bool().unwrap_or(false),
                minimized: item["minimized"].as_bool().unwrap_or(false),
                keep_below: item["keep_below"].as_bool().unwrap_or(false),
                output,
            });
        }
        self.windows = parsed;
    }

    fn refresh_outputs(&mut self) {
        if let Ok((outs, modes)) = query_kscreen_outputs(&self.kscreen_bin) {
            self.outputs = outs;
            self.mode_ids = modes;
        }
    }
}

impl Drop for KwinScriptBackend {
    fn drop(&mut self) {
        self.shutdown();
    }
}

impl KwinBackend for KwinScriptBackend {
    fn name(&self) -> &'static str {
        "script"
    }

    fn event_fd(&self) -> Option<RawFd> {
        Some(self.dbus.as_raw_fd())
    }

    fn poll_events(&mut self) -> io::Result<bool> {
        loop {
            match self.dbus.try_read_message()? {
                Some(msg) => self.handle_dbus_message(msg),
                None => break,
            }
        }
        // Keep the long-poll alive before D-Bus hits its default 25 s method call timeout.
        if let Some(poll) = &self.pending_poll {
            if poll.received_at.elapsed() >= HEARTBEAT_INTERVAL {
                let poll = self.pending_poll.take().unwrap();
                let mut body = Vec::new();
                marshal_string(&mut body, "");
                let _ = self.dbus.set_nonblocking(false);
                let _ = self
                    .dbus
                    .send_method_return(&poll.sender, poll.serial, "s", &body);
                let _ = self.dbus.set_nonblocking(true);
            }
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
        if let Some(w) = self.windows.iter_mut().find(|w| w.uuid == uuid) {
            w.minimized = false;
            w.keep_below = false;
        }
        for w in &mut self.windows {
            w.active = w.uuid == uuid;
        }
        self.queue_js_command(json!({"op": "focus", "uuid": uuid}))
    }

    fn set_fullscreen(&mut self, uuid: &str, enable: bool) -> bool {
        if let Some(w) = self.windows.iter_mut().find(|w| w.uuid == uuid) {
            w.fullscreen = enable;
        }
        self.queue_js_command(json!({"op": "fullscreen", "uuid": uuid, "enable": enable}))
    }

    fn close_window(&mut self, uuid: &str) -> bool {
        self.queue_js_command(json!({"op": "close", "uuid": uuid}))
    }

    fn move_window_to_output(&mut self, uuid: &str, output_name: &str) -> bool {
        if !valid_output_name(output_name) {
            return false;
        }
        if let Some(w) = self.windows.iter_mut().find(|w| w.uuid == uuid) {
            w.output = Some(output_name.to_string());
        }
        self.queue_js_command(json!({
            "op": "move_to_output",
            "uuid": uuid,
            "output": output_name
        }))
    }

    fn set_window_hidden(&mut self, uuid: &str, hidden: bool) -> bool {
        if let Some(w) = self.windows.iter_mut().find(|w| w.uuid == uuid) {
            w.minimized = hidden;
            w.keep_below = hidden;
            if hidden {
                w.active = false;
            }
        }
        self.queue_js_command(json!({"op": "set_hidden", "uuid": uuid, "hidden": hidden}))
    }

    fn set_no_focus(&mut self, uuid: &str) -> bool {
        self.queue_js_command(json!({"op": "no_focus", "uuid": uuid}))
    }

    fn set_output_power(&mut self, target: &OutputTarget, on: bool) -> bool {
        let Some(args) = build_kscreen_power_args(target, on) else {
            return false;
        };
        let ok = Command::new(&self.kscreen_bin)
            .args(&args)
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            match target {
                OutputTarget::All => {
                    for o in &mut self.outputs {
                        o.power = on;
                    }
                }
                OutputTarget::Named(name) => {
                    if let Some(o) = self.outputs.iter_mut().find(|o| o.name == *name) {
                        o.power = on;
                    }
                }
            }
        }
        ok
    }

    fn set_output_mode(
        &mut self,
        output: &str,
        width: u32,
        height: u32,
        refresh_mhz: u32,
        _custom: bool,
    ) -> bool {
        let mode_id = self.mode_ids.get(output).and_then(|list| {
            list.iter()
                .filter(|(_, m)| m.width == width && m.height == height)
                .min_by_key(|(_, m)| m.refresh.abs_diff(refresh_mhz))
                .map(|(id, _)| id.as_str())
        });
        let Some(args) = build_kscreen_mode_args(output, width, height, refresh_mhz, mode_id)
        else {
            return false;
        };
        let ok = Command::new(&self.kscreen_bin)
            .args(&args)
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            self.refresh_outputs();
        }
        ok
    }

    fn enable_output(&mut self, output: &str, transform: Option<u32>) -> bool {
        let Some(args) = build_kscreen_enable_args(output, transform) else {
            return false;
        };
        let ok = Command::new(&self.kscreen_bin)
            .args(&args)
            .status()
            .is_ok_and(|s| s.success());
        if ok {
            self.refresh_outputs();
        }
        ok
    }

    fn focus_output(&mut self, output: &str) -> bool {
        if !self.outputs.iter().any(|o| o.name == output) {
            return false;
        }
        self.focused_output = Some(output.to_string());
        true
    }

    fn grab_screenshot(&mut self, output: Option<&str>, path: &Path) -> bool {
        dbus_shot::capture_via_dbus(output, path).is_ok()
    }

    fn shutdown(&mut self) {
        if self.unloaded {
            return;
        }
        self.unloaded = true;
        let _ = self.queue_js_command(json!({"op": "stop"}));
        let _ = self.dbus.set_nonblocking(false);
        let _ = unload_kwin_script(&mut self.dbus, PLUGIN_NAME);
        let _ = std::fs::remove_file(&self.script_path);
    }
}

/// Validates a D-Bus well-known bus name and renders the embedded `kwin_bridge.js` template.
pub fn render_kwin_bridge_js(bus_name: &str) -> io::Result<String> {
    let valid = !bus_name.is_empty()
        && bus_name.contains('.')
        && bus_name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'));
    if !valid {
        return Err(io::Error::new(
            ErrorKind::InvalidInput,
            "invalid D-Bus bus name for KWin bridge script",
        ));
    }
    Ok(KWIN_BRIDGE_JS_TEMPLATE.replace("__POCKET_KWIN_BUS__", bus_name))
}

fn write_private_script(source: &str) -> io::Result<PathBuf> {
    let base_dir = std::env::var("XDG_RUNTIME_DIR")
        .map(PathBuf::from)
        .unwrap_or_else(|_| std::env::temp_dir());
    let path = base_dir.join(format!("pocket-kwin-bridge-{}.js", std::process::id()));
    let _ = std::fs::remove_file(&path);
    let mut file = OpenOptions::new()
        .create_new(true)
        .write(true)
        .mode(0o600)
        .open(&path)?;
    file.write_all(source.as_bytes())?;
    file.flush()?;
    Ok(path)
}

fn unload_kwin_script(dbus: &mut DbusConn, plugin_name: &str) -> io::Result<()> {
    let mut body = Vec::new();
    marshal_string(&mut body, plugin_name);
    let _ = dbus.call_method(
        "org.kde.KWin",
        "/Scripting",
        "org.kde.kwin.Scripting",
        "unloadScript",
        "s",
        &body,
        None,
    )?;
    Ok(())
}

fn load_and_start_kwin_script(
    dbus: &mut DbusConn,
    script_path: &Path,
    plugin_name: &str,
) -> io::Result<()> {
    let path_str = script_path
        .to_str()
        .ok_or_else(|| io::Error::new(ErrorKind::InvalidInput, "non-UTF-8 script path"))?;
    let mut body = Vec::new();
    marshal_string(&mut body, path_str);
    marshal_string(&mut body, plugin_name);
    let reply = dbus.call_method(
        "org.kde.KWin",
        "/Scripting",
        "org.kde.kwin.Scripting",
        "loadScript",
        "ss",
        &body,
        None,
    )?;
    let mut reader = DbusReader::new(&reply.body, reply.little_endian);
    let script_id = reader.read_i32()?;
    if script_id < 0 {
        return Err(io::Error::other("KWin Scripting loadScript returned -1"));
    }
    // Start the script via KWin 6's `/Scripting/Script<id> run` (with fallback to `/Scripting start`).
    let script_obj = format!("/Scripting/Script{script_id}");
    if dbus
        .call_method(
            "org.kde.KWin",
            &script_obj,
            "org.kde.kwin.Script",
            "run",
            "",
            &[],
            None,
        )
        .is_err()
    {
        let _ = dbus.call_method(
            "org.kde.KWin",
            "/Scripting",
            "org.kde.kwin.Scripting",
            "start",
            "",
            &[],
            None,
        )?;
    }
    Ok(())
}

fn query_kscreen_outputs(
    kscreen_bin: &Path,
) -> io::Result<(Vec<OutputRecord>, HashMap<String, Vec<(String, ModeRecord)>>)> {
    let out = Command::new(kscreen_bin).arg("-j").output()?;
    if !out.status.success() {
        return Err(io::Error::other("kscreen-doctor -j failed"));
    }
    parse_kscreen_json(&out.stdout)
}

/// Builds strict argument vectors for `kscreen-doctor` output power changes (zero shell interpolation).
pub fn build_kscreen_power_args(target: &OutputTarget, on: bool) -> Option<Vec<String>> {
    match target {
        OutputTarget::All => Some(vec!["--dpms".into(), if on { "on" } else { "off" }.into()]),
        OutputTarget::Named(name) => {
            if !valid_output_name(name) {
                return None;
            }
            let verb = if on { "enable" } else { "disable" };
            Some(vec![format!("output.{name}.{verb}")])
        }
    }
}

/// Builds strict argument vectors for `kscreen-doctor` output mode switching.
pub fn build_kscreen_mode_args(
    output: &str,
    width: u32,
    height: u32,
    refresh_mhz: u32,
    mode_id: Option<&str>,
) -> Option<Vec<String>> {
    if !valid_output_name(output) || width == 0 || height == 0 {
        return None;
    }
    let mode_spec = match mode_id {
        Some(id) if !id.is_empty() && id.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) => {
            id.to_string()
        }
        _ => {
            let hz = (refresh_mhz + 500) / 1000;
            format!("{width}x{height}@{hz}")
        }
    };
    Some(vec![
        format!("output.{output}.enable"),
        format!("output.{output}.mode.{mode_spec}"),
    ])
}

/// Builds strict argument vectors for `kscreen-doctor` output enable + optional rotation transform.
pub fn build_kscreen_enable_args(output: &str, transform: Option<u32>) -> Option<Vec<String>> {
    if !valid_output_name(output) {
        return None;
    }
    let mut args = vec![format!("output.{output}.enable")];
    if let Some(deg) = transform {
        let rot = match deg {
            0 => "none",
            90 => "right",
            180 => "inverted",
            270 => "left",
            _ => return None,
        };
        args.push(format!("output.{output}.rotation.{rot}"));
    }
    Some(args)
}

/// Parses `kscreen-doctor -j` JSON into `OutputRecord` entries plus per-output mode IDs.
///
/// Connected outputs are reported as `active: true` with `power: enabled` so dual-screen
/// power-off transitions keep the connected panel visible in `GET_OUTPUTS` (matching Sway's
/// `output <NAME> power off` contract).
pub fn parse_kscreen_json(
    raw: &[u8],
) -> io::Result<(Vec<OutputRecord>, HashMap<String, Vec<(String, ModeRecord)>>)> {
    let root: Value = serde_json::from_slice(raw)
        .map_err(|e| io::Error::new(ErrorKind::InvalidData, format!("kscreen JSON: {e}")))?;
    let arr = root["outputs"]
        .as_array()
        .ok_or_else(|| io::Error::new(ErrorKind::InvalidData, "missing outputs array"))?;

    let mut outputs = Vec::new();
    let mut mode_ids = HashMap::new();

    for o in arr {
        if o["connected"].as_bool() != Some(true) {
            continue;
        }
        let Some(name) = o["name"].as_str().filter(|n| valid_output_name(n)) else {
            continue;
        };
        let enabled = o["enabled"].as_bool().unwrap_or(false);
        let x = o["pos"]["x"].as_i64().unwrap_or(0) as i32;
        let y = o["pos"]["y"].as_i64().unwrap_or(0) as i32;
        let scale = o["scale"].as_f64().filter(|s| *s > 0.0).unwrap_or(1.0);
        let transform = match o["rotation"].as_u64().unwrap_or(1) {
            2 => "270",
            4 => "180",
            8 => "90",
            _ => "normal",
        }
        .to_string();
        let make = o["edid"]["vendor"].as_str().unwrap_or("").to_string();
        let model = o["edid"]["name"].as_str().unwrap_or("").to_string();
        let current_mode_id = o["currentModeId"]
            .as_str()
            .map(str::to_string)
            .or_else(|| o["currentModeId"].as_i64().map(|n| n.to_string()));

        let mut modes = Vec::new();
        let mut id_pairs = Vec::new();
        let mut current_mode = None;
        if let Some(m_arr) = o["modes"].as_array() {
            for m in m_arr {
                let w = m["size"]["width"].as_u64().unwrap_or(0) as u32;
                let h = m["size"]["height"].as_u64().unwrap_or(0) as u32;
                let refresh = m["refreshRate"]
                    .as_f64()
                    .map(|hz| (hz * 1000.0).round() as u32)
                    .unwrap_or(60000);
                if w == 0 || h == 0 {
                    continue;
                }
                let rec = ModeRecord {
                    width: w,
                    height: h,
                    refresh,
                };
                let id_str = m["id"]
                    .as_str()
                    .map(str::to_string)
                    .or_else(|| m["id"].as_i64().map(|n| n.to_string()))
                    .unwrap_or_default();
                if current_mode_id.as_deref() == Some(id_str.as_str()) {
                    current_mode = Some(rec);
                }
                modes.push(rec);
                if !id_str.is_empty() {
                    id_pairs.push((id_str, rec));
                }
            }
        }
        let rect_w = o["size"]["width"]
            .as_u64()
            .map(|v| v as u32)
            .filter(|&v| v > 0)
            .or_else(|| current_mode.map(|m| m.width))
            .unwrap_or(0);
        let rect_h = o["size"]["height"]
            .as_u64()
            .map(|v| v as u32)
            .filter(|&v| v > 0)
            .or_else(|| current_mode.map(|m| m.height))
            .unwrap_or(0);

        outputs.push(OutputRecord {
            name: name.to_string(),
            make,
            model,
            active: true,
            power: enabled,
            transform,
            scale,
            rect: RectRecord {
                x,
                y,
                width: rect_w,
                height: rect_h,
            },
            current_mode: current_mode.or_else(|| modes.first().copied()),
            modes,
        });
        mode_ids.insert(name.to_string(), id_pairs);
    }

    Ok((outputs, mode_ids))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_kscreen_doctor_json_and_preserves_connected_disabled_panel() {
        let sample = br#"{
            "outputs": [
                {
                    "id": 1,
                    "name": "eDP-1",
                    "connected": true,
                    "enabled": true,
                    "pos": {"x": 0, "y": 0},
                    "size": {"width": 1280, "height": 800},
                    "scale": 1.0,
                    "rotation": 8,
                    "currentModeId": "1",
                    "edid": {"vendor": "Valve", "name": "Deck OLED"},
                    "modes": [
                        {"id": "1", "refreshRate": 90.0, "size": {"width": 1280, "height": 800}}
                    ]
                },
                {
                    "id": 2,
                    "name": "DP-1",
                    "connected": true,
                    "enabled": false,
                    "pos": {"x": 1280, "y": 0},
                    "size": {"width": 1920, "height": 1080},
                    "scale": 1.0,
                    "rotation": 1,
                    "currentModeId": "2",
                    "modes": [
                        {"id": "2", "refreshRate": 60.0, "size": {"width": 1920, "height": 1080}}
                    ]
                },
                {
                    "id": 3,
                    "name": "HDMI-A-1",
                    "connected": false,
                    "enabled": false
                }
            ]
        }"#;
        let (outs, mode_ids) = parse_kscreen_json(sample).unwrap();
        assert_eq!(outs.len(), 2, "disconnected HDMI-A-1 must be filtered out");
        assert_eq!(outs[0].name, "eDP-1");
        assert_eq!(outs[0].transform, "90");
        assert!(outs[0].active && outs[0].power);
        assert_eq!(outs[0].current_mode.unwrap().refresh, 90000);

        assert_eq!(outs[1].name, "DP-1");
        assert!(outs[1].active, "connected disabled panel stays active for dual-screen detection");
        assert!(!outs[1].power, "disabled panel reports power=false");
        assert_eq!(mode_ids["DP-1"][0].0, "2");
    }

    #[test]
    fn kscreen_and_bridge_js_reject_injection_inputs() {
        assert!(build_kscreen_power_args(&OutputTarget::Named("DP-1;rm -rf /".into()), false).is_none());
        assert!(build_kscreen_mode_args("DP-1 && evil", 1920, 1080, 60000, None).is_none());
        assert!(build_kscreen_enable_args("DP-1", Some(45)).is_none());
        assert_eq!(
            build_kscreen_enable_args("eDP-1", Some(90)),
            Some(vec![
                "output.eDP-1.enable".into(),
                "output.eDP-1.rotation.right".into(),
            ])
        );
        assert_eq!(
            build_kscreen_mode_args("DP-1", 1920, 1080, 60000, Some("42")),
            Some(vec!["output.DP-1.enable".into(), "output.DP-1.mode.42".into()])
        );

        // Bus name validation + embedded JS template integrity.
        assert!(render_kwin_bridge_js("bad;quote\"name").is_err());
        let rendered = render_kwin_bridge_js("xyz.pocketui.KwinBridge.p1234").unwrap();
        assert!(rendered.contains("xyz.pocketui.KwinBridge.p1234"));
        assert!(!rendered.contains("__POCKET_KWIN_BUS__"));
        assert!(rendered.contains("workspace.windowList()"));
        assert!(rendered.contains("NextCommand"));
        assert!(rendered.contains("OutputsChanged"));
    }
}
