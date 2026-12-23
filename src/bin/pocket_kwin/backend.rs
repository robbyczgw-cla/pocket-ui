//! Window-manager bridge state machine and `KwinBackend` trait for `pocket-kwin`.
//!
//! Translates the shared Sway IPC contract (`sway_ipc_server` + `wm_contract`) into
//! backend-agnostic window/output operations, managing stable container IDs, deduplicated
//! `for_window`/`no_focus` rules, and an idempotent KWin scratchpad equivalent for dual-screen
//! emulator handover.

use std::collections::{HashMap, HashSet};
use std::io;
use std::os::fd::RawFd;
use std::path::Path;

use pocket_ui::sway_ipc_server::{Criteria, IpcHandler};
use pocket_ui::wm_contract::{
    outputs_json, tree_json_with_default_output, valid_output_name, version_json, workspaces_json,
    ContractAction, DualRule, OutputRecord, OutputTarget, VersionRecord, WindowRecord,
    WorkspaceRecord,
};

/// Live window record exposed by a concrete KWin backend.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct BackendWindow {
    /// Stable compositor-native identifier (KWin internal UUID).
    pub uuid: String,
    pub app_id: Option<String>,
    pub class: Option<String>,
    pub title: String,
    pub pid: Option<i32>,
    pub active: bool,
    pub fullscreen: bool,
    pub minimized: bool,
    pub keep_below: bool,
    pub output: Option<String>,
}

/// Abstract backend interface implemented by:
/// - `WaylandBackend` (authorized Plasma Wayland protocols),
/// - `KwinScriptBackend` (unprivileged KDE Plasma 6 Desktop KWin scripting + `kscreen-doctor`),
/// - `FakeBackend` (deterministic host contract tests).
pub trait KwinBackend {
    /// Short backend identifier reported in `GET_VERSION`.
    fn name(&self) -> &'static str;

    /// Optional pollable file descriptor waking the main event loop on backend events.
    fn event_fd(&self) -> Option<RawFd> {
        None
    }

    /// Drains pending backend events. Returns `Ok(true)` if the output list or geometry changed
    /// and `EVENT_OUTPUT` should be pushed to subscribed IPC clients.
    fn poll_events(&mut self) -> io::Result<bool>;

    /// Snapshot of currently mapped windows.
    fn windows(&self) -> &[BackendWindow];

    /// Snapshot of currently connected outputs.
    fn outputs(&self) -> &[OutputRecord];

    /// Currently focused output name reported by the backend, if any.
    fn focused_output(&self) -> Option<String>;

    /// Activates and raises the window identified by `uuid`.
    fn focus_window(&mut self, uuid: &str) -> bool;

    /// Sets fullscreen state on the window identified by `uuid`.
    fn set_fullscreen(&mut self, uuid: &str, enable: bool) -> bool;

    /// Requests the window identified by `uuid` to close cleanly.
    fn close_window(&mut self, uuid: &str) -> bool;

    /// Moves the window identified by `uuid` onto `output_name`.
    fn move_window_to_output(&mut self, uuid: &str, output_name: &str) -> bool;

    /// Hides or restores a window for the KWin scratchpad equivalent (`Power::Emulator`).
    /// Must be idempotent: hiding an already hidden window leaves it hidden.
    fn set_window_hidden(&mut self, uuid: &str, hidden: bool) -> bool;

    /// Marks a window as non-focus-stealing when supported by the backend.
    fn set_no_focus(&mut self, uuid: &str) -> bool {
        let _ = uuid;
        true
    }

    /// Powers one named output or all outputs on or off.
    fn set_output_power(&mut self, target: &OutputTarget, on: bool) -> bool;

    /// Applies a display mode (`refresh_mhz` in millihertz) to `output`.
    fn set_output_mode(
        &mut self,
        output: &str,
        width: u32,
        height: u32,
        refresh_mhz: u32,
        custom: bool,
    ) -> bool;

    /// Enables `output`, powers it on, and optionally applies rotation transform (0/90/180/270).
    fn enable_output(&mut self, output: &str, transform: Option<u32>) -> bool;

    /// Focuses `output` as the active output for new windows and `GET_WORKSPACES`.
    fn focus_output(&mut self, output: &str) -> bool;

    /// Captures `output` (or the active window when `None`) into an atomic PNG at `path`.
    fn grab_screenshot(&mut self, output: Option<&str>, path: &Path) -> bool;

    /// Releases compositor-side resources (such as a loaded KWin 6 script) on exit.
    fn shutdown(&mut self) {}
}

/// Bridge state translating Sway IPC messages to a `KwinBackend`.
pub struct BridgeState<B: KwinBackend> {
    backend: B,
    uuid_to_con: HashMap<String, i64>,
    next_con_id: i64,
    rules: Vec<DualRule>,
    seen_windows: HashSet<String>,
    scratchpad_uuids: HashSet<String>,
    scratchpad_criteria: Vec<Criteria>,
    floating_uuids: HashSet<String>,
    focused_output: Option<String>,
    last_focused_uuid: Option<String>,
}

impl<B: KwinBackend> BridgeState<B> {
    pub fn new(backend: B) -> Self {
        let focused_output = backend
            .focused_output()
            .or_else(|| backend.outputs().iter().find(|o| o.active).map(|o| o.name.clone()));
        let mut state = Self {
            backend,
            uuid_to_con: HashMap::new(),
            next_con_id: 100,
            rules: Vec::new(),
            seen_windows: HashSet::new(),
            scratchpad_uuids: HashSet::new(),
            scratchpad_criteria: Vec::new(),
            floating_uuids: HashSet::new(),
            focused_output,
            last_focused_uuid: None,
        };
        state.sync_from_backend();
        state
    }

    #[cfg(test)]
    pub fn backend(&self) -> &B {
        &self.backend
    }

    pub fn event_fd(&self) -> Option<RawFd> {
        self.backend.event_fd()
    }

    /// Drains backend events, synchronizes newly mapped windows against installed rules, and
    /// returns `Ok(true)` when outputs changed.
    pub fn poll_backend(&mut self) -> io::Result<bool> {
        let outputs_changed = self.backend.poll_events()?;
        self.sync_from_backend();
        Ok(outputs_changed)
    }

    pub fn shutdown(&mut self) {
        self.backend.shutdown();
    }

    #[cfg(test)]
    pub fn rules(&self) -> &[DualRule] {
        &self.rules
    }

    /// Synchronizes container IDs, prunes unmapped windows, applies `for_window` / `no_focus`
    /// rules to newly arrived windows, and prevents `no_focus` windows from keeping active focus.
    pub fn sync_from_backend(&mut self) {
        let current_windows: Vec<BackendWindow> = self.backend.windows().to_vec();
        let live_uuids: HashSet<String> = current_windows.iter().map(|w| w.uuid.clone()).collect();

        // Prune unmapped windows from tracking tables.
        self.uuid_to_con.retain(|uuid, _| live_uuids.contains(uuid));
        self.seen_windows.retain(|uuid| live_uuids.contains(uuid));
        self.scratchpad_uuids.retain(|uuid| live_uuids.contains(uuid));
        self.floating_uuids.retain(|uuid| live_uuids.contains(uuid));
        if let Some(last) = &self.last_focused_uuid {
            if !live_uuids.contains(last) {
                self.last_focused_uuid = None;
            }
        }

        // Assign stable container IDs and discover newly mapped windows.
        let mut newly_mapped = Vec::new();
        for w in &current_windows {
            self.con_id_for(&w.uuid);
            if self.seen_windows.insert(w.uuid.clone()) {
                newly_mapped.push(w.clone());
            }
        }

        // Record the latest non-no_focus active window before enforcing rules on new windows.
        for w in &current_windows {
            if w.active && !self.matches_no_focus(w) && !self.scratchpad_uuids.contains(&w.uuid) {
                self.last_focused_uuid = Some(w.uuid.clone());
                if let Some(out) = &w.output {
                    if self.has_output(out) {
                        self.focused_output = Some(out.clone());
                    }
                }
            }
        }

        // Apply installed rules and pending scratchpad hide requests to newly arrived windows.
        let rules_snapshot = self.rules.clone();
        for w in &newly_mapped {
            let no_focus = self.matches_no_focus(w);
            if no_focus {
                self.backend.set_no_focus(&w.uuid);
            }
            for rule in &rules_snapshot {
                if let DualRule::ForWindow { criteria, actions } = rule {
                    if self.window_matches(w, criteria) {
                        self.apply_rule_actions(&w.uuid, actions, no_focus);
                    }
                }
            }
            let pending_hide = self
                .scratchpad_criteria
                .iter()
                .any(|c| self.window_matches(w, c));
            if pending_hide {
                self.scratchpad_uuids.insert(w.uuid.clone());
                self.backend.set_window_hidden(&w.uuid, true);
            }
        }

        // Enforce no_focus: if a no_focus window grabbed active focus, restore focus to the last
        // non-no_focus window (or pocket-ui).
        let stolen = self
            .backend
            .windows()
            .iter()
            .any(|w| w.active && self.matches_no_focus(w));
        if stolen {
            self.restore_focus_away_from_no_focus();
        }

        // Ensure focused_output points at a still-existing active output when available.
        if self.focused_output.as_deref().is_none_or(|o| !self.has_output(o)) {
            self.focused_output = self
                .backend
                .focused_output()
                .filter(|o| self.has_output(o))
                .or_else(|| self.backend.outputs().iter().find(|o| o.active).map(|o| o.name.clone()));
        }
    }

    fn con_id_for(&mut self, uuid: &str) -> i64 {
        if let Some(&id) = self.uuid_to_con.get(uuid) {
            return id;
        }
        let id = self.next_con_id;
        self.next_con_id += 1;
        self.uuid_to_con.insert(uuid.to_string(), id);
        id
    }

    fn has_output(&self, name: &str) -> bool {
        self.backend.outputs().iter().any(|o| o.name == name)
    }

    fn window_matches(&self, w: &BackendWindow, criteria: &Criteria) -> bool {
        let con_id = self.uuid_to_con.get(&w.uuid).copied().unwrap_or(0);
        criteria.matches(con_id, w.pid, w.app_id.as_deref(), w.class.as_deref())
    }

    fn matches_no_focus(&self, w: &BackendWindow) -> bool {
        self.rules.iter().any(|rule| match rule {
            DualRule::NoFocus { criteria } => self.window_matches(w, criteria),
            DualRule::ForWindow { .. } => false,
        })
    }

    fn restore_focus_away_from_no_focus(&mut self) {
        let target = self
            .last_focused_uuid
            .clone()
            .filter(|u| {
                self.backend
                    .windows()
                    .iter()
                    .any(|w| w.uuid == *u && !self.matches_no_focus(w) && !self.scratchpad_uuids.contains(&w.uuid))
            })
            .or_else(|| {
                self.backend
                    .windows()
                    .iter()
                    .find(|w| {
                        w.app_id.as_deref() == Some("pocket-ui")
                            && !self.matches_no_focus(w)
                            && !self.scratchpad_uuids.contains(&w.uuid)
                    })
                    .map(|w| w.uuid.clone())
            })
            .or_else(|| {
                self.backend
                    .windows()
                    .iter()
                    .find(|w| !self.matches_no_focus(w) && !self.scratchpad_uuids.contains(&w.uuid))
                    .map(|w| w.uuid.clone())
            });
        if let Some(uuid) = target {
            self.backend.focus_window(&uuid);
            self.last_focused_uuid = Some(uuid);
        }
    }

    fn apply_rule_actions(&mut self, uuid: &str, actions: &[ContractAction], no_focus: bool) {
        for act in actions {
            match act {
                ContractAction::MoveContainerToOutput(out) => {
                    if self.has_output(out) {
                        self.backend.move_window_to_output(uuid, out);
                    }
                }
                ContractAction::Fullscreen(enable) => {
                    self.backend.set_fullscreen(uuid, *enable);
                }
                ContractAction::Focus => {
                    if !no_focus {
                        self.backend.focus_window(uuid);
                        self.last_focused_uuid = Some(uuid.to_string());
                    }
                }
                ContractAction::Floating(enable) => {
                    if *enable {
                        self.floating_uuids.insert(uuid.to_string());
                    } else {
                        self.floating_uuids.remove(uuid);
                    }
                }
                _ => {}
            }
        }
    }

    fn install_rule(&mut self, rule: DualRule) -> bool {
        // Deduplicate identical rules and replace any older output-placement rule for the same
        // criteria so repeated reconnects never accumulate rules.
        if let DualRule::ForWindow { criteria, actions } = &rule {
            let has_move = actions
                .iter()
                .any(|a| matches!(a, ContractAction::MoveContainerToOutput(_)));
            if has_move {
                self.rules.retain(|existing| match existing {
                    DualRule::ForWindow { criteria: c, actions: acts } if c == criteria => {
                        !acts.iter().any(|a| matches!(a, ContractAction::MoveContainerToOutput(_)))
                    }
                    _ => true,
                });
            }
        }
        if !self.rules.contains(&rule) {
            self.rules.push(rule.clone());
        }

        // Apply immediately to any already-mapped matching windows.
        let windows: Vec<BackendWindow> = self.backend.windows().to_vec();
        match &rule {
            DualRule::NoFocus { criteria } => {
                let mut need_restore = false;
                for w in &windows {
                    if self.window_matches(w, criteria) {
                        self.backend.set_no_focus(&w.uuid);
                        if w.active {
                            need_restore = true;
                        }
                    }
                }
                if need_restore {
                    self.restore_focus_away_from_no_focus();
                }
            }
            DualRule::ForWindow { criteria, actions } => {
                for w in &windows {
                    if self.window_matches(w, criteria) {
                        let no_focus = self.matches_no_focus(w);
                        self.apply_rule_actions(&w.uuid, actions, no_focus);
                    }
                }
            }
        }
        true
    }

    fn matching_uuids(&self, criteria: Option<&Criteria>) -> Vec<String> {
        let Some(c) = criteria else {
            return self
                .backend
                .windows()
                .iter()
                .find(|w| w.active)
                .map(|w| vec![w.uuid.clone()])
                .unwrap_or_default();
        };
        self.backend
            .windows()
            .iter()
            .filter(|w| self.window_matches(w, c))
            .map(|w| w.uuid.clone())
            .collect()
    }

    fn preferred_output_for(&self, w: &BackendWindow) -> Option<String> {
        for rule in &self.rules {
            if let DualRule::ForWindow { criteria, actions } = rule {
                if self.window_matches(w, criteria) {
                    for act in actions {
                        if let ContractAction::MoveContainerToOutput(out) = act {
                            if self.has_output(out) {
                                return Some(out.clone());
                            }
                        }
                    }
                }
            }
        }
        None
    }

    fn execute_contract_action(&mut self, criteria: Option<&Criteria>, action: ContractAction) -> bool {
        match action {
            ContractAction::ForWindow { .. } | ContractAction::NoFocus { .. } => {
                let Some(rule) = action.into_dual_rule() else {
                    return false;
                };
                self.install_rule(rule)
            }
            ContractAction::MoveContainerToOutput(out) => {
                if !self.has_output(&out) {
                    return false;
                }
                let uuids = self.matching_uuids(criteria);
                let mut ok = true;
                for uuid in uuids {
                    ok &= self.backend.move_window_to_output(&uuid, &out);
                }
                ok
            }
            ContractAction::FocusOutput(out) => {
                if !self.has_output(&out) {
                    return false;
                }
                if !self.backend.focus_output(&out) {
                    return false;
                }
                self.focused_output = Some(out.clone());
                // Focus a non-no_focus window on that output if one exists (preferring pocket-ui).
                let candidate = self
                    .backend
                    .windows()
                    .iter()
                    .find(|w| {
                        w.output.as_deref() == Some(out.as_str())
                            && w.app_id.as_deref() == Some("pocket-ui")
                            && !self.matches_no_focus(w)
                            && !self.scratchpad_uuids.contains(&w.uuid)
                    })
                    .or_else(|| {
                        self.backend.windows().iter().find(|w| {
                            w.output.as_deref() == Some(out.as_str())
                                && !self.matches_no_focus(w)
                                && !self.scratchpad_uuids.contains(&w.uuid)
                        })
                    })
                    .map(|w| w.uuid.clone());
                if let Some(uuid) = candidate {
                    self.backend.focus_window(&uuid);
                    self.last_focused_uuid = Some(uuid);
                }
                true
            }
            ContractAction::MoveWorkspaceToOutput(out) => {
                if !self.has_output(&out) {
                    return false;
                }
                let ok = self.backend.focus_output(&out);
                if !ok {
                    return false;
                }
                self.focused_output = Some(out.clone());
                // Move pocket-ui and any non-second-screen active game window to the target output.
                let to_move: Vec<String> = self
                    .backend
                    .windows()
                    .iter()
                    .filter(|w| {
                        !self.matches_no_focus(w)
                            && w.app_id.as_deref() != Some("pocket-ui-second")
                            && (w.active || w.app_id.as_deref() == Some("pocket-ui"))
                    })
                    .map(|w| w.uuid.clone())
                    .collect();
                for uuid in to_move {
                    self.backend.move_window_to_output(&uuid, &out);
                }
                true
            }
            ContractAction::MoveScratchpad => {
                // Idempotent hide: remember criteria for future windows and hide all current matches.
                if let Some(c) = criteria {
                    if !self.scratchpad_criteria.contains(c) {
                        self.scratchpad_criteria.push(c.clone());
                    }
                }
                let uuids = self.matching_uuids(criteria);
                let mut ok = true;
                for uuid in uuids {
                    self.scratchpad_uuids.insert(uuid.clone());
                    ok &= self.backend.set_window_hidden(&uuid, true);
                }
                ok
            }
            ContractAction::ScratchpadShow => {
                // Idempotent restore: clear pending criteria and unhide matching windows without
                // letting no_focus windows steal focus.
                if let Some(c) = criteria {
                    self.scratchpad_criteria.retain(|existing| existing != c);
                }
                let uuids = self.matching_uuids(criteria);
                let mut ok = true;
                let mut restored_no_focus = false;
                for uuid in uuids {
                    self.scratchpad_uuids.remove(&uuid);
                    ok &= self.backend.set_window_hidden(&uuid, false);
                    let window_snap = self
                        .backend
                        .windows()
                        .iter()
                        .find(|w| w.uuid == uuid)
                        .cloned();
                    if let Some(w) = window_snap {
                        let target_out = self
                            .preferred_output_for(&w)
                            .or_else(|| self.focused_output.clone());
                        if let Some(out) = target_out {
                            if self.has_output(&out) {
                                self.backend.move_window_to_output(&uuid, &out);
                            }
                        }
                        if self.matches_no_focus(&w) {
                            restored_no_focus = true;
                        }
                    }
                }
                if restored_no_focus {
                    self.restore_focus_away_from_no_focus();
                }
                ok
            }
            ContractAction::Floating(enable) => {
                let uuids = self.matching_uuids(criteria);
                for uuid in uuids {
                    if enable {
                        self.floating_uuids.insert(uuid);
                    } else {
                        self.floating_uuids.remove(&uuid);
                    }
                }
                true
            }
            ContractAction::Fullscreen(enable) => {
                let uuids = self.matching_uuids(criteria);
                let mut ok = true;
                for uuid in uuids {
                    ok &= self.backend.set_fullscreen(&uuid, enable);
                }
                ok
            }
            ContractAction::Focus => {
                let uuids = self.matching_uuids(criteria);
                if let Some(uuid) = uuids.last() {
                    let ok = self.backend.focus_window(uuid);
                    if ok {
                        let is_no_focus = self
                            .backend
                            .windows()
                            .iter()
                            .find(|w| w.uuid == *uuid)
                            .is_some_and(|w| self.matches_no_focus(w));
                        if !is_no_focus {
                            self.last_focused_uuid = Some(uuid.clone());
                        }
                    }
                    return ok;
                }
                // Matching Sway's criteria command semantics: valid criteria with 0 matching nodes
                // succeeds as a no-op so multi-target fallback sequences (Wayland + XWayland) pass.
                criteria.is_some()
            }
            ContractAction::Kill => {
                let uuids = self.matching_uuids(criteria);
                let mut ok = true;
                for uuid in uuids {
                    ok &= self.backend.close_window(&uuid);
                }
                ok
            }
            ContractAction::OutputPower { target, on } => {
                if let OutputTarget::Named(name) = &target {
                    if !self.has_output(name) {
                        return false;
                    }
                }
                self.backend.set_output_power(&target, on)
            }
            ContractAction::OutputMode {
                output,
                width,
                height,
                refresh_mhz,
                custom,
            } => {
                if !self.has_output(&output) {
                    return false;
                }
                self.backend
                    .set_output_mode(&output, width, height, refresh_mhz, custom)
            }
            ContractAction::OutputModeline { output, args } => {
                if !self.has_output(&output) {
                    return false;
                }
                let Some((width, height, refresh_mhz)) = parse_modeline_dimensions(&args) else {
                    return false;
                };
                self.backend
                    .set_output_mode(&output, width, height, refresh_mhz, true)
            }
            ContractAction::OutputEnablePowerOn { output, transform } => {
                if !self.has_output(&output) {
                    return false;
                }
                self.backend.enable_output(&output, transform)
            }
            ContractAction::PocketGrab { output, path } => {
                if let Some(out) = output.as_deref() {
                    if !self.has_output(out) {
                        return false;
                    }
                }
                self.backend.grab_screenshot(output.as_deref(), Path::new(&path))
            }
        }
    }
}

impl<B: KwinBackend> IpcHandler for BridgeState<B> {
    fn version(&self) -> serde_json::Value {
        version_json(&VersionRecord {
            major: 1,
            minor: 10,
            patch: 0,
            human_readable: format!(
                "pocket-kwin {} ({})",
                pocket_ui::update::app_version(),
                self.backend.name()
            ),
        })
    }

    fn workspaces(&self) -> serde_json::Value {
        let outputs = self.backend.outputs();
        let active_outputs: Vec<&OutputRecord> = outputs.iter().filter(|o| o.active).collect();
        let focused = self
            .focused_output
            .as_deref()
            .filter(|name| active_outputs.iter().any(|o| o.name == *name))
            .or_else(|| active_outputs.first().map(|o| o.name.as_str()));

        let workspaces: Vec<WorkspaceRecord> = if active_outputs.is_empty() {
            vec![WorkspaceRecord {
                name: "1".into(),
                focused: true,
                output: "default".into(),
            }]
        } else {
            active_outputs
                .iter()
                .enumerate()
                .map(|(idx, out)| WorkspaceRecord {
                    name: (idx + 1).to_string(),
                    focused: focused == Some(out.name.as_str()),
                    output: out.name.clone(),
                })
                .collect()
        };
        workspaces_json(&workspaces)
    }

    fn outputs(&self) -> serde_json::Value {
        outputs_json(self.backend.outputs())
    }

    fn tree(&self) -> serde_json::Value {
        let default_out = self
            .focused_output
            .as_deref()
            .or_else(|| self.backend.outputs().first().map(|o| o.name.as_str()))
            .unwrap_or("default");
        let records: Vec<WindowRecord> = self
            .backend
            .windows()
            .iter()
            .map(|w| {
                let hidden = self.scratchpad_uuids.contains(&w.uuid) || w.minimized;
                WindowRecord {
                    id: self.uuid_to_con.get(&w.uuid).copied().unwrap_or(0),
                    app_id: w.app_id.clone(),
                    class: w.class.clone(),
                    name: w.title.clone(),
                    pid: w.pid,
                    focused: w.active && !hidden,
                    visible: !hidden,
                    floating: self.floating_uuids.contains(&w.uuid),
                    output: w.output.clone(),
                }
            })
            .collect();
        tree_json_with_default_output(default_out, &records)
    }

    fn run_action(
        &mut self,
        criteria: Option<&Criteria>,
        action: &str,
        _peer_pid: Option<i32>,
    ) -> bool {
        let parsed = ContractAction::parse(action).or_else(|| parse_extra_action(action));
        let Some(contract_action) = parsed else {
            return false;
        };
        let ok = self.execute_contract_action(criteria, contract_action);
        self.sync_from_backend();
        ok
    }
}

/// Parses Sway aliases that map directly onto existing `ContractAction` variants,
/// notably `output <name|*> dpms on|off`.
fn parse_extra_action(action: &str) -> Option<ContractAction> {
    let rest = action.trim().strip_prefix("output ")?;
    let mut parts = rest.split_whitespace();
    let raw_target = parts.next()?;
    let target = if raw_target == "*" {
        OutputTarget::All
    } else if valid_output_name(raw_target) {
        OutputTarget::Named(raw_target.to_string())
    } else {
        return None;
    };
    let tail: Vec<&str> = parts.collect();
    match tail.as_slice() {
        ["dpms", "on"] => Some(ContractAction::OutputPower { target, on: true }),
        ["dpms", "off"] => Some(ContractAction::OutputPower { target, on: false }),
        _ => None,
    }
}

/// Extracts `(width, height, refresh_mhz)` from a standard X11/CEA modeline:
/// `<pixel_clock_mhz> <hdisp> <hsync_start> <hsync_end> <htotal> <vdisp> <vsync_start> <vsync_end> <vtotal> ...`
pub fn parse_modeline_dimensions(args: &str) -> Option<(u32, u32, u32)> {
    let tokens: Vec<&str> = args.split_whitespace().collect();
    if tokens.len() < 9 {
        return None;
    }
    let clock_mhz: f64 = tokens[0].parse().ok()?;
    let hdisp: u32 = tokens[1].parse().ok()?;
    let htotal: u32 = tokens[4].parse().ok()?;
    let vdisp: u32 = tokens[5].parse().ok()?;
    let vtotal: u32 = tokens[8].parse().ok()?;
    if !clock_mhz.is_finite() || clock_mhz <= 0.0 || hdisp == 0 || vdisp == 0 || htotal == 0 || vtotal == 0 {
        return None;
    }
    let hz = (clock_mhz * 1_000_000.0) / (htotal as f64 * vtotal as f64);
    let refresh_mhz = (hz * 1000.0).round() as u32;
    Some((hdisp, vdisp, refresh_mhz))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fake::FakeBackend;
    use pocket_ui::sway_ipc_server::run_command_line;
    use pocket_ui::wm_contract::{ModeRecord, RectRecord};

    fn sample_output(name: &str, x: i32, y: i32, w: u32, h: u32) -> OutputRecord {
        OutputRecord {
            name: name.into(),
            make: "Test".into(),
            model: "Panel".into(),
            active: true,
            power: true,
            transform: "normal".into(),
            scale: 1.0,
            rect: RectRecord { x, y, width: w, height: h },
            current_mode: Some(ModeRecord { width: w, height: h, refresh: 60000 }),
            modes: vec![ModeRecord { width: w, height: h, refresh: 60000 }],
        }
    }

    #[test]
    fn rule_deduplication_no_focus_and_idempotent_scratchpad() {
        let mut fake = FakeBackend::with_outputs(vec![
            sample_output("DSI-2", 0, 0, 1024, 768),
            sample_output("DSI-1", 0, 768, 1024, 768),
        ]);
        fake.add_window(BackendWindow {
            uuid: "ui-1".into(),
            app_id: Some("pocket-ui".into()),
            class: None,
            title: "pocket-ui".into(),
            pid: Some(100),
            active: true,
            fullscreen: true,
            minimized: false,
            keep_below: false,
            output: Some("DSI-2".into()),
        });
        let mut bridge = BridgeState::new(fake);

        let rule_cmd = r#"for_window [app_id="pocket-ui-second"] move container to output DSI-1; for_window [app_id="pocket-ui-second"] fullscreen enable; no_focus [app_id="pocket-ui-second"]"#;
        run_command_line(&mut bridge, rule_cmd, None);
        run_command_line(&mut bridge, rule_cmd, None);
        assert_eq!(bridge.rules().len(), 3, "re-installing identical rules must deduplicate");

        // Second window maps on DSI-2 attempting to steal focus -> bridge moves to DSI-1 and keeps focus on pocket-ui.
        bridge.backend.add_window(BackendWindow {
            uuid: "sec-1".into(),
            app_id: Some("pocket-ui-second".into()),
            class: None,
            title: "pocket-ui game info".into(),
            pid: Some(100),
            active: true,
            fullscreen: false,
            minimized: false,
            keep_below: false,
            output: Some("DSI-2".into()),
        });
        bridge.sync_from_backend();

        let sec = bridge.backend().windows().iter().find(|w| w.uuid == "sec-1").unwrap();
        assert_eq!(sec.output.as_deref(), Some("DSI-1"));
        assert!(sec.fullscreen);
        assert!(!sec.active, "no_focus window must not retain active focus");
        let ui = bridge.backend().windows().iter().find(|w| w.uuid == "ui-1").unwrap();
        assert!(ui.active, "focus must stay on pocket-ui");

        // Double move scratchpad must remain hidden (idempotent, never toggles).
        run_command_line(&mut bridge, r#"[app_id="pocket-ui-second"] move scratchpad"#, None);
        run_command_line(&mut bridge, r#"[app_id="pocket-ui-second"] move scratchpad"#, None);
        let sec = bridge.backend().windows().iter().find(|w| w.uuid == "sec-1").unwrap();
        assert!(sec.minimized && sec.keep_below);

        // Scratchpad show restores visibility without stealing focus.
        run_command_line(
            &mut bridge,
            r#"[app_id="pocket-ui-second"] scratchpad show, floating disable, fullscreen enable"#,
            None,
        );
        let sec = bridge.backend().windows().iter().find(|w| w.uuid == "sec-1").unwrap();
        assert!(!sec.minimized && !sec.keep_below);
        assert!(sec.fullscreen);
        assert!(!sec.active);
    }

    #[test]
    fn dpms_alias_and_modeline_parse() {
        let (w, h, mhz) =
            parse_modeline_dimensions("148.50 1920 2008 2052 2200 1080 1084 1089 1125 +hsync +vsync")
                .unwrap();
        assert_eq!((w, h, mhz), (1920, 1080, 60000));

        assert_eq!(
            parse_extra_action("output DSI-1 dpms off"),
            Some(ContractAction::OutputPower {
                target: OutputTarget::Named("DSI-1".into()),
                on: false,
            })
        );
        assert_eq!(
            parse_extra_action("output * dpms on"),
            Some(ContractAction::OutputPower {
                target: OutputTarget::All,
                on: true,
            })
        );
        assert!(parse_extra_action("output bad;name dpms off").is_none());
    }
}
