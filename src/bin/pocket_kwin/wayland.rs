//! Backend A: Authorized Plasma Wayland protocol backend for `pocket-kwin`.
//!
//! Uses `org_kde_plasma_window_management` (window list, focus, fullscreen, close, `send_to_output`),
//! `kde_output_device_v2` + `kde_output_management_v2` (outputs, modes, transforms, hotplug),
//! `org_kde_kwin_dpms_manager` (display power, with `kscreen-doctor` fallback), and Session D-Bus
//! `org.kde.KWin.ScreenShot2` (`dbus_shot`) for `pocket_grab`.
//!
//! When running on unprivileged KDE Plasma 6 Desktop sessions where KWin restricts
//! `org_kde_plasma_window_management`, `WaylandBackend::connect()` returns an error so
//! `--backend auto` falls back cleanly to `KwinScriptBackend`.

use std::collections::HashMap;
use std::io::{self, ErrorKind};
use std::os::fd::{AsFd, AsRawFd, RawFd};
use std::path::Path;
use std::process::Command;

use pocket_ui::wm_contract::{valid_output_name, ModeRecord, OutputRecord, OutputTarget, RectRecord};
use wayland_client::protocol::wl_output::{self, WlOutput};
use wayland_client::protocol::wl_registry::{self, WlRegistry};
use wayland_client::{event_created_child, Connection, Dispatch, EventQueue, Proxy, QueueHandle};
use wayland_protocols_plasma::dpms::client::org_kde_kwin_dpms::{self, OrgKdeKwinDpms};
use wayland_protocols_plasma::dpms::client::org_kde_kwin_dpms_manager::OrgKdeKwinDpmsManager;
use wayland_protocols_plasma::output_device::v2::client::kde_output_device_mode_v2::{
    self, KdeOutputDeviceModeV2,
};
use wayland_protocols_plasma::output_device::v2::client::kde_output_device_v2::{
    self, KdeOutputDeviceV2,
};
use wayland_protocols_plasma::output_management::v2::client::kde_output_configuration_v2::{
    self, KdeOutputConfigurationV2,
};
use wayland_protocols_plasma::output_management::v2::client::kde_output_management_v2::KdeOutputManagementV2;
use wayland_protocols_plasma::plasma_window_management::client::org_kde_plasma_window::{
    self, OrgKdePlasmaWindow,
};
use wayland_protocols_plasma::plasma_window_management::client::org_kde_plasma_window_management::{
    self, OrgKdePlasmaWindowManagement,
};

use crate::backend::{BackendWindow, KwinBackend};
use crate::dbus_shot;

// org_kde_plasma_window_management.state bitflags
const STATE_ACTIVE: u32 = 0x1;
const STATE_MINIMIZED: u32 = 0x2;
const STATE_FULLSCREEN: u32 = 0x8;
const STATE_KEEP_BELOW: u32 = 0x20;
const STATE_SKIPTASKBAR: u32 = 0x1000;
const STATE_SKIPSWITCHER: u32 = 0x40000;

// org_kde_kwin_dpms.mode values
const DPMS_ON: u32 = 0;
const DPMS_OFF: u32 = 3;

struct TrackedWindow {
    proxy: OrgKdePlasmaWindow,
    uuid: String,
    app_id: Option<String>,
    class: Option<String>,
    title: String,
    pid: Option<i32>,
    state: u32,
    geom: (i32, i32, u32, u32),
    explicit_output: Option<String>,
}

struct TrackedWlOutput {
    proxy: WlOutput,
    name: Option<String>,
    dpms: Option<OrgKdeKwinDpms>,
    dpms_supported: bool,
    dpms_on: bool,
}

struct TrackedMode {
    proxy: KdeOutputDeviceModeV2,
    width: u32,
    height: u32,
    refresh: u32,
    removed: bool,
}

struct TrackedOutputDevice {
    proxy: KdeOutputDeviceV2,
    name: String,
    make: String,
    model: String,
    enabled: bool,
    transform: i32,
    scale: f64,
    x: i32,
    y: i32,
    modes: Vec<TrackedMode>,
    current_mode_id: Option<wayland_client::backend::ObjectId>,
}

#[derive(Default)]
struct WlState {
    _registry: Option<WlRegistry>,
    window_mgr: Option<OrgKdePlasmaWindowManagement>,
    output_mgr: Option<KdeOutputManagementV2>,
    dpms_mgr: Option<OrgKdeKwinDpmsManager>,

    windows: HashMap<String, TrackedWindow>,
    wl_outputs: HashMap<u32, TrackedWlOutput>,
    output_devices: HashMap<u32, TrackedOutputDevice>,

    cached_windows: Vec<BackendWindow>,
    cached_outputs: Vec<OutputRecord>,
    focused_output: Option<String>,
    outputs_dirty: bool,
    config_result: Option<bool>,
}

impl WlState {
    fn rebuild_snapshots(&mut self) {
        let mut outs = Vec::with_capacity(self.output_devices.len());
        let mut names_sorted: Vec<u32> = self.output_devices.keys().copied().collect();
        names_sorted.sort_unstable();

        for gname in names_sorted {
            let Some(dev) = self.output_devices.get(&gname) else {
                continue;
            };
            if dev.name.is_empty() {
                continue;
            }
            let dpms_on = self
                .wl_outputs
                .values()
                .find(|w| w.name.as_deref() == Some(dev.name.as_str()))
                .map_or(true, |w| w.dpms_on);

            let modes: Vec<ModeRecord> = dev
                .modes
                .iter()
                .filter(|m| !m.removed && m.width > 0 && m.height > 0)
                .map(|m| ModeRecord {
                    width: m.width,
                    height: m.height,
                    refresh: m.refresh,
                })
                .collect();
            let current_mode = dev
                .current_mode_id
                .as_ref()
                .and_then(|id| dev.modes.iter().find(|m| m.proxy.id() == *id && !m.removed))
                .map(|m| ModeRecord {
                    width: m.width,
                    height: m.height,
                    refresh: m.refresh,
                })
                .or_else(|| modes.first().copied());
            let (rect_w, rect_h) = current_mode
                .map(|m| (m.width, m.height))
                .unwrap_or((0, 0));

            outs.push(OutputRecord {
                name: dev.name.clone(),
                make: dev.make.clone(),
                model: dev.model.clone(),
                active: dev.enabled,
                power: dev.enabled && dpms_on,
                transform: transform_to_str(dev.transform).to_string(),
                scale: if dev.scale > 0.0 { dev.scale } else { 1.0 },
                rect: RectRecord {
                    x: dev.x,
                    y: dev.y,
                    width: rect_w,
                    height: rect_h,
                },
                current_mode,
                modes,
            });
        }
        self.cached_outputs = outs;

        let mut win_keys: Vec<String> = self.windows.keys().cloned().collect();
        win_keys.sort();
        let mut wins = Vec::with_capacity(win_keys.len());
        for uuid in win_keys {
            let Some(w) = self.windows.get(&uuid) else {
                continue;
            };
            let inferred_output = w
                .explicit_output
                .clone()
                .filter(|name| self.cached_outputs.iter().any(|o| o.name == *name))
                .or_else(|| infer_output_for_geometry(&self.cached_outputs, w.geom));
            wins.push(BackendWindow {
                uuid: w.uuid.clone(),
                app_id: w.app_id.clone(),
                class: w.class.clone(),
                title: w.title.clone(),
                pid: w.pid,
                active: (w.state & STATE_ACTIVE) != 0,
                fullscreen: (w.state & STATE_FULLSCREEN) != 0,
                minimized: (w.state & STATE_MINIMIZED) != 0,
                keep_below: (w.state & STATE_KEEP_BELOW) != 0,
                output: inferred_output,
            });
        }
        self.cached_windows = wins;
    }

    fn bind_dpms_for_all(&mut self, qh: &QueueHandle<Self>) {
        let Some(dpms_mgr) = self.dpms_mgr.clone() else {
            return;
        };
        for (&gname, wl_out) in &mut self.wl_outputs {
            if wl_out.dpms.is_none() {
                let dpms = dpms_mgr.get(&wl_out.proxy, qh, gname);
                wl_out.dpms = Some(dpms);
            }
        }
    }
}

fn transform_to_str(transform: i32) -> &'static str {
    match transform {
        1 => "90",
        2 => "180",
        3 => "270",
        4 => "flipped",
        5 => "flipped-90",
        6 => "flipped-180",
        7 => "flipped-270",
        _ => "normal",
    }
}

fn degrees_to_transform(deg: u32) -> Option<i32> {
    match deg {
        0 => Some(0),
        90 => Some(1),
        180 => Some(2),
        270 => Some(3),
        _ => None,
    }
}

fn infer_output_for_geometry(outputs: &[OutputRecord], geom: (i32, i32, u32, u32)) -> Option<String> {
    let (x, y, w, h) = geom;
    if w > 0 && h > 0 {
        let cx = x.saturating_add((w / 2) as i32);
        let cy = y.saturating_add((h / 2) as i32);
        for o in outputs {
            let r = o.rect;
            if cx >= r.x
                && cx < r.x.saturating_add(r.width as i32)
                && cy >= r.y
                && cy < r.y.saturating_add(r.height as i32)
            {
                return Some(o.name.clone());
            }
        }
    }
    outputs.iter().find(|o| o.active).map(|o| o.name.clone())
}

impl Dispatch<WlRegistry, ()> for WlState {
    fn event(
        state: &mut Self,
        registry: &WlRegistry,
        event: wl_registry::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            wl_registry::Event::Global {
                name,
                interface,
                version,
            } => match interface.as_str() {
                "org_kde_plasma_window_management" if state.window_mgr.is_none() => {
                    let ver = version.min(18);
                    let mgr: OrgKdePlasmaWindowManagement = registry.bind(name, ver, qh, ());
                    state.window_mgr = Some(mgr);
                }
                "kde_output_management_v2" if state.output_mgr.is_none() => {
                    let ver = version.min(12);
                    let mgr: KdeOutputManagementV2 = registry.bind(name, ver, qh, ());
                    state.output_mgr = Some(mgr);
                }
                "org_kde_kwin_dpms_manager" if state.dpms_mgr.is_none() => {
                    let mgr: OrgKdeKwinDpmsManager = registry.bind(name, 1, qh, ());
                    state.dpms_mgr = Some(mgr);
                    state.bind_dpms_for_all(qh);
                }
                "wl_output" => {
                    let ver = version.min(4);
                    let proxy: WlOutput = registry.bind(name, ver, qh, name);
                    let dpms = state.dpms_mgr.as_ref().map(|m| m.get(&proxy, qh, name));
                    state.wl_outputs.insert(
                        name,
                        TrackedWlOutput {
                            proxy,
                            name: None,
                            dpms,
                            dpms_supported: false,
                            dpms_on: true,
                        },
                    );
                }
                "kde_output_device_v2" => {
                    let ver = version.min(11);
                    let proxy: KdeOutputDeviceV2 = registry.bind(name, ver, qh, name);
                    state.output_devices.insert(
                        name,
                        TrackedOutputDevice {
                            proxy,
                            name: String::new(),
                            make: String::new(),
                            model: String::new(),
                            enabled: true,
                            transform: 0,
                            scale: 1.0,
                            x: 0,
                            y: 0,
                            modes: Vec::new(),
                            current_mode_id: None,
                        },
                    );
                    state.outputs_dirty = true;
                }
                _ => {}
            },
            wl_registry::Event::GlobalRemove { name } => {
                if state.wl_outputs.remove(&name).is_some() {
                    state.outputs_dirty = true;
                }
                if state.output_devices.remove(&name).is_some() {
                    state.outputs_dirty = true;
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<WlOutput, u32> for WlState {
    fn event(
        state: &mut Self,
        _: &WlOutput,
        event: wl_output::Event,
        gname: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        if let wl_output::Event::Name { name } = event {
            if let Some(o) = state.wl_outputs.get_mut(gname) {
                o.name = Some(name);
            }
        }
    }
}

impl Dispatch<OrgKdeKwinDpmsManager, ()> for WlState {
    fn event(
        _: &mut Self,
        _: &OrgKdeKwinDpmsManager,
        _: <OrgKdeKwinDpmsManager as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<OrgKdeKwinDpms, u32> for WlState {
    fn event(
        state: &mut Self,
        _: &OrgKdeKwinDpms,
        event: org_kde_kwin_dpms::Event,
        gname: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(o) = state.wl_outputs.get_mut(gname) else {
            return;
        };
        match event {
            org_kde_kwin_dpms::Event::Supported { supported } => {
                o.dpms_supported = supported != 0;
            }
            org_kde_kwin_dpms::Event::Mode { mode } => {
                let on = mode == DPMS_ON;
                if o.dpms_on != on {
                    o.dpms_on = on;
                    state.outputs_dirty = true;
                }
            }
            org_kde_kwin_dpms::Event::Done => {}
            _ => {}
        }
    }
}

impl Dispatch<OrgKdePlasmaWindowManagement, ()> for WlState {
    fn event(
        state: &mut Self,
        mgr: &OrgKdePlasmaWindowManagement,
        event: org_kde_plasma_window_management::Event,
        _: &(),
        _: &Connection,
        qh: &QueueHandle<Self>,
    ) {
        match event {
            org_kde_plasma_window_management::Event::WindowWithUuid { id: _, uuid } => {
                if !state.windows.contains_key(&uuid) {
                    let proxy = mgr.get_window_by_uuid(uuid.clone(), qh, uuid.clone());
                    state.windows.insert(
                        uuid.clone(),
                        TrackedWindow {
                            proxy,
                            uuid,
                            app_id: None,
                            class: None,
                            title: String::new(),
                            pid: None,
                            state: 0,
                            geom: (0, 0, 0, 0),
                            explicit_output: None,
                        },
                    );
                }
            }
            org_kde_plasma_window_management::Event::Window { id } if mgr.version() < 13 => {
                let uuid = format!("win-{id}");
                if !state.windows.contains_key(&uuid) {
                    let proxy = mgr.get_window(id, qh, uuid.clone());
                    state.windows.insert(
                        uuid.clone(),
                        TrackedWindow {
                            proxy,
                            uuid,
                            app_id: None,
                            class: None,
                            title: String::new(),
                            pid: None,
                            state: 0,
                            geom: (0, 0, 0, 0),
                            explicit_output: None,
                        },
                    );
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<OrgKdePlasmaWindow, String> for WlState {
    fn event(
        state: &mut Self,
        proxy: &OrgKdePlasmaWindow,
        event: org_kde_plasma_window::Event,
        uuid: &String,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            org_kde_plasma_window::Event::TitleChanged { title } => {
                if let Some(w) = state.windows.get_mut(uuid) {
                    w.title = title;
                }
            }
            org_kde_plasma_window::Event::AppIdChanged { app_id } => {
                if let Some(w) = state.windows.get_mut(uuid) {
                    w.app_id = (!app_id.is_empty()).then_some(app_id);
                }
            }
            org_kde_plasma_window::Event::ResourceNameChanged { resource_name } => {
                if let Some(w) = state.windows.get_mut(uuid) {
                    w.class = (!resource_name.is_empty()).then_some(resource_name);
                }
            }
            org_kde_plasma_window::Event::PidChanged { pid } => {
                if let Some(w) = state.windows.get_mut(uuid) {
                    w.pid = (pid > 0).then_some(pid as i32);
                }
            }
            org_kde_plasma_window::Event::StateChanged { flags } => {
                if let Some(w) = state.windows.get_mut(uuid) {
                    w.state = flags;
                }
            }
            org_kde_plasma_window::Event::Geometry {
                x,
                y,
                width,
                height,
            } => {
                if let Some(w) = state.windows.get_mut(uuid) {
                    w.geom = (x, y, width, height);
                }
            }
            org_kde_plasma_window::Event::Unmapped => {
                state.windows.remove(uuid);
                if proxy.version() >= 4 {
                    proxy.destroy();
                }
            }
            _ => {}
        }
    }
}

impl Dispatch<KdeOutputDeviceV2, u32> for WlState {
    fn event(
        state: &mut Self,
        _: &KdeOutputDeviceV2,
        event: kde_output_device_v2::Event,
        gname: &u32,
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let Some(dev) = state.output_devices.get_mut(gname) else {
            return;
        };
        match event {
            kde_output_device_v2::Event::Name { name } => {
                dev.name = name;
            }
            kde_output_device_v2::Event::Geometry {
                x,
                y,
                make,
                model,
                transform,
                ..
            } => {
                dev.x = x;
                dev.y = y;
                dev.make = make;
                dev.model = model;
                dev.transform = transform;
            }
            kde_output_device_v2::Event::Scale { factor } => {
                dev.scale = factor;
            }
            kde_output_device_v2::Event::Enabled { enabled } => {
                dev.enabled = enabled != 0;
            }
            kde_output_device_v2::Event::Mode { mode } => {
                dev.modes.push(TrackedMode {
                    proxy: mode,
                    width: 0,
                    height: 0,
                    refresh: 0,
                    removed: false,
                });
            }
            kde_output_device_v2::Event::CurrentMode { mode } => {
                dev.current_mode_id = Some(mode.id());
            }
            kde_output_device_v2::Event::Done => {
                state.outputs_dirty = true;
            }
            _ => {}
        }
    }

    event_created_child!(WlState, KdeOutputDeviceV2, [
        kde_output_device_v2::EVT_MODE_OPCODE => (KdeOutputDeviceModeV2, ()),
    ]);
}

impl Dispatch<KdeOutputDeviceModeV2, ()> for WlState {
    fn event(
        state: &mut Self,
        proxy: &KdeOutputDeviceModeV2,
        event: kde_output_device_mode_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        let target_id = proxy.id();
        for dev in state.output_devices.values_mut() {
            if let Some(mode) = dev.modes.iter_mut().find(|m| m.proxy.id() == target_id) {
                match event {
                    kde_output_device_mode_v2::Event::Size { width, height } => {
                        mode.width = width.max(0) as u32;
                        mode.height = height.max(0) as u32;
                    }
                    kde_output_device_mode_v2::Event::Refresh { refresh } => {
                        mode.refresh = refresh.max(0) as u32;
                    }
                    kde_output_device_mode_v2::Event::Removed => {
                        mode.removed = true;
                    }
                    _ => {}
                }
                break;
            }
        }
    }
}

impl Dispatch<KdeOutputManagementV2, ()> for WlState {
    fn event(
        _: &mut Self,
        _: &KdeOutputManagementV2,
        _: <KdeOutputManagementV2 as Proxy>::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
    }
}

impl Dispatch<KdeOutputConfigurationV2, ()> for WlState {
    fn event(
        state: &mut Self,
        _: &KdeOutputConfigurationV2,
        event: kde_output_configuration_v2::Event,
        _: &(),
        _: &Connection,
        _: &QueueHandle<Self>,
    ) {
        match event {
            kde_output_configuration_v2::Event::Applied => state.config_result = Some(true),
            kde_output_configuration_v2::Event::Failed => state.config_result = Some(false),
            _ => {}
        }
    }
}

/// Authorized Plasma Wayland backend.
pub struct WaylandBackend {
    conn: Connection,
    queue: EventQueue<WlState>,
    state: WlState,
}

impl WaylandBackend {
    /// Connects to the active Wayland display and verifies that KWin exposes
    /// `org_kde_plasma_window_management` (authorized session).
    pub fn connect() -> io::Result<Self> {
        let conn = Connection::connect_to_env()
            .map_err(|e| io::Error::new(ErrorKind::NotFound, format!("Wayland connect: {e}")))?;
        let mut queue: EventQueue<WlState> = conn.new_event_queue();
        let qh = queue.handle();
        let display = conn.display();
        let registry = display.get_registry(&qh, ());

        let mut state = WlState {
            _registry: Some(registry),
            ..WlState::default()
        };

        // First roundtrip discovers globals; second roundtrip receives initial window & output events.
        queue
            .roundtrip(&mut state)
            .map_err(|e| io::Error::other(format!("Wayland roundtrip 1: {e}")))?;
        if state.window_mgr.is_none() {
            return Err(io::Error::new(
                ErrorKind::PermissionDenied,
                "compositor did not advertise org_kde_plasma_window_management",
            ));
        }
        queue
            .roundtrip(&mut state)
            .map_err(|e| io::Error::other(format!("Wayland roundtrip 2: {e}")))?;

        state.outputs_dirty = false;
        state.rebuild_snapshots();
        state.focused_output = state
            .cached_outputs
            .iter()
            .find(|o| o.active)
            .map(|o| o.name.clone());

        Ok(Self { conn, queue, state })
    }

    fn flush_and_sync(&mut self) -> bool {
        let _ = self.conn.flush();
        if self.queue.roundtrip(&mut self.state).is_err() {
            return false;
        }
        self.state.rebuild_snapshots();
        true
    }

    fn apply_output_config(
        &mut self,
        configure: impl FnOnce(&KdeOutputConfigurationV2, &WlState) -> bool,
    ) -> bool {
        let Some(mgr) = self.state.output_mgr.clone() else {
            return false;
        };
        let qh = self.queue.handle();
        let cfg = mgr.create_configuration(&qh, ());
        self.state.config_result = None;
        if !configure(&cfg, &self.state) {
            cfg.destroy();
            return false;
        }
        cfg.apply();
        let _ = self.conn.flush();
        let ok = self.queue.roundtrip(&mut self.state).is_ok()
            && self.state.config_result.unwrap_or(false);
        cfg.destroy();
        let _ = self.conn.flush();
        self.state.rebuild_snapshots();
        ok
    }

    fn fallback_kscreen_dpms(target: &OutputTarget, on: bool) -> bool {
        match target {
            OutputTarget::All => Command::new("kscreen-doctor")
                .args(["--dpms", if on { "on" } else { "off" }])
                .status()
                .is_ok_and(|s| s.success()),
            OutputTarget::Named(name) => {
                if !valid_output_name(name) {
                    return false;
                }
                let action = if on { "enable" } else { "disable" };
                Command::new("kscreen-doctor")
                    .arg(format!("output.{name}.{action}"))
                    .status()
                    .is_ok_and(|s| s.success())
            }
        }
    }
}

impl KwinBackend for WaylandBackend {
    fn name(&self) -> &'static str {
        "wayland"
    }

    fn event_fd(&self) -> Option<RawFd> {
        Some(self.conn.as_fd().as_raw_fd())
    }

    fn poll_events(&mut self) -> io::Result<bool> {
        let _ = self.conn.flush();
        if let Some(guard) = self.queue.prepare_read() {
            match guard.read() {
                Ok(_) => {}
                Err(wayland_client::backend::WaylandError::Io(e))
                    if e.kind() == ErrorKind::WouldBlock => {}
                Err(e) => return Err(io::Error::other(format!("Wayland read error: {e}"))),
            }
        }
        self.queue
            .dispatch_pending(&mut self.state)
            .map_err(|e| io::Error::other(format!("Wayland dispatch error: {e}")))?;
        self.state.rebuild_snapshots();
        let dirty = self.state.outputs_dirty;
        self.state.outputs_dirty = false;
        Ok(dirty)
    }

    fn windows(&self) -> &[BackendWindow] {
        &self.state.cached_windows
    }

    fn outputs(&self) -> &[OutputRecord] {
        &self.state.cached_outputs
    }

    fn focused_output(&self) -> Option<String> {
        self.state.focused_output.clone()
    }

    fn focus_window(&mut self, uuid: &str) -> bool {
        let Some(w) = self.state.windows.get(uuid) else {
            return false;
        };
        // Clear minimized/keep_below and activate the window.
        w.proxy.set_state(
            STATE_ACTIVE | STATE_MINIMIZED | STATE_KEEP_BELOW,
            STATE_ACTIVE,
        );
        self.flush_and_sync()
    }

    fn set_fullscreen(&mut self, uuid: &str, enable: bool) -> bool {
        let Some(w) = self.state.windows.get(uuid) else {
            return false;
        };
        w.proxy
            .set_state(STATE_FULLSCREEN, if enable { STATE_FULLSCREEN } else { 0 });
        self.flush_and_sync()
    }

    fn close_window(&mut self, uuid: &str) -> bool {
        let Some(w) = self.state.windows.get(uuid) else {
            return false;
        };
        w.proxy.close();
        let _ = self.conn.flush();
        true
    }

    fn move_window_to_output(&mut self, uuid: &str, output_name: &str) -> bool {
        let Some(wl_out) = self
            .state
            .wl_outputs
            .values()
            .find(|o| o.name.as_deref() == Some(output_name))
            .map(|o| o.proxy.clone())
        else {
            return false;
        };
        let Some(w) = self.state.windows.get_mut(uuid) else {
            return false;
        };
        if w.proxy.version() >= 15 {
            w.proxy.send_to_output(&wl_out);
            w.explicit_output = Some(output_name.to_string());
            return self.flush_and_sync();
        }
        false
    }

    fn set_window_hidden(&mut self, uuid: &str, hidden: bool) -> bool {
        let Some(w) = self.state.windows.get(uuid) else {
            return false;
        };
        let mask = STATE_MINIMIZED | STATE_KEEP_BELOW | STATE_SKIPTASKBAR | STATE_SKIPSWITCHER;
        let flags = if hidden { mask } else { 0 };
        w.proxy.set_state(mask, flags);
        self.flush_and_sync()
    }

    fn set_no_focus(&mut self, uuid: &str) -> bool {
        let Some(w) = self.state.windows.get(uuid) else {
            return false;
        };
        w.proxy.set_state(
            STATE_SKIPTASKBAR | STATE_SKIPSWITCHER,
            STATE_SKIPTASKBAR | STATE_SKIPSWITCHER,
        );
        let _ = self.conn.flush();
        true
    }

    fn set_output_power(&mut self, target: &OutputTarget, on: bool) -> bool {
        let mode = if on { DPMS_ON } else { DPMS_OFF };
        let mut used_dpms = false;
        for wl_out in self.state.wl_outputs.values() {
            let matches = match target {
                OutputTarget::All => true,
                OutputTarget::Named(name) => wl_out.name.as_deref() == Some(name.as_str()),
            };
            if matches {
                if let Some(dpms) = wl_out.dpms.as_ref().filter(|_| wl_out.dpms_supported) {
                    dpms.set(mode);
                    used_dpms = true;
                }
            }
        }
        if used_dpms {
            return self.flush_and_sync();
        }
        Self::fallback_kscreen_dpms(target, on)
    }

    fn set_output_mode(
        &mut self,
        output: &str,
        width: u32,
        height: u32,
        refresh_mhz: u32,
        _custom: bool,
    ) -> bool {
        self.apply_output_config(|cfg, st| {
            let Some(dev) = st.output_devices.values().find(|d| d.name == output) else {
                return false;
            };
            let best_mode = dev
                .modes
                .iter()
                .filter(|m| !m.removed && m.width == width && m.height == height)
                .min_by_key(|m| m.refresh.abs_diff(refresh_mhz));
            let Some(mode) = best_mode else {
                return false;
            };
            cfg.enable(&dev.proxy, 1);
            cfg.mode(&dev.proxy, &mode.proxy);
            true
        })
    }

    fn enable_output(&mut self, output: &str, transform: Option<u32>) -> bool {
        let t_val = match transform {
            Some(deg) => match degrees_to_transform(deg) {
                Some(v) => Some(v),
                None => return false,
            },
            None => None,
        };
        let cfg_ok = self.apply_output_config(|cfg, st| {
            let Some(dev) = st.output_devices.values().find(|d| d.name == output) else {
                return false;
            };
            cfg.enable(&dev.proxy, 1);
            if let Some(t) = t_val {
                cfg.transform(&dev.proxy, t);
            }
            true
        });
        let pwr_ok = self.set_output_power(&OutputTarget::Named(output.to_string()), true);
        cfg_ok && pwr_ok
    }

    fn focus_output(&mut self, output: &str) -> bool {
        if !self.state.cached_outputs.iter().any(|o| o.name == output) {
            return false;
        }
        self.state.focused_output = Some(output.to_string());
        true
    }

    fn grab_screenshot(&mut self, output: Option<&str>, path: &Path) -> bool {
        dbus_shot::capture_via_dbus(output, path).is_ok()
    }
}
