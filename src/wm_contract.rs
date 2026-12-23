//! Window-manager-agnostic dual-screen and window-control contract.
//!
//! Defines the typed data models, JSON serializers and structured command parser shared by
//! Sway-compatible bridges (`pocket-fb`, `pocket-kwin`) and cross-WM contract tests so every
//! bridge implements the exact schema expected by `control.rs`, `second_screen.rs`,
//! `display_out.rs`, `sleep.rs` and `standalone.rs`.

use std::collections::BTreeMap;

use serde_json::{json, Value};

use crate::sway_ipc_server::{parse_command, split_actions, Criteria};

/// Whether an output connector name is safe to pass through IPC commands and display tools.
/// Matches the character set enforced by `second_screen::find`.
pub fn valid_output_name(name: &str) -> bool {
    !name.is_empty() && name.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b))
}

/// One window entry exposed through `GET_TREE`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WindowRecord {
    pub id: i64,
    pub app_id: Option<String>,
    pub class: Option<String>,
    pub name: String,
    pub pid: Option<i32>,
    pub focused: bool,
    pub visible: bool,
    pub floating: bool,
    pub output: Option<String>,
}

/// Output rectangle in layout coordinates.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct RectRecord {
    pub x: i32,
    pub y: i32,
    pub width: u32,
    pub height: u32,
}

/// One display mode (`refresh` in millihertz, e.g. 60000 for 60 Hz).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ModeRecord {
    pub width: u32,
    pub height: u32,
    pub refresh: u32,
}

/// One output entry exposed through `GET_OUTPUTS`.
#[derive(Clone, Debug, PartialEq)]
pub struct OutputRecord {
    pub name: String,
    pub make: String,
    pub model: String,
    pub active: bool,
    pub power: bool,
    pub transform: String,
    pub scale: f64,
    pub rect: RectRecord,
    pub current_mode: Option<ModeRecord>,
    pub modes: Vec<ModeRecord>,
}

/// One workspace entry exposed through `GET_WORKSPACES`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WorkspaceRecord {
    pub name: String,
    pub focused: bool,
    pub output: String,
}

/// Version payload exposed through `GET_VERSION`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct VersionRecord {
    pub major: u32,
    pub minor: u32,
    pub patch: u32,
    pub human_readable: String,
}

/// Stored window placement or focus rule installed by `for_window` / `no_focus`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum DualRule {
    ForWindow {
        criteria: Criteria,
        actions: Vec<ContractAction>,
    },
    NoFocus {
        criteria: Criteria,
    },
}

/// Target of an `output ... power on|off` command.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum OutputTarget {
    All,
    Named(String),
}

/// Structured representation of every IPC command action used by pocket-ui.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ContractAction {
    ForWindow {
        criteria: Criteria,
        actions: Vec<ContractAction>,
    },
    NoFocus {
        criteria: Criteria,
    },
    MoveContainerToOutput(String),
    FocusOutput(String),
    MoveScratchpad,
    ScratchpadShow,
    Floating(bool),
    Fullscreen(bool),
    Focus,
    Kill,
    OutputPower {
        target: OutputTarget,
        on: bool,
    },
    OutputMode {
        output: String,
        width: u32,
        height: u32,
        refresh_mhz: u32,
        custom: bool,
    },
    OutputModeline {
        output: String,
        args: String,
    },
    OutputEnablePowerOn {
        output: String,
        transform: Option<u32>,
    },
    MoveWorkspaceToOutput(String),
    PocketGrab {
        output: Option<String>,
        path: String,
    },
}

impl ContractAction {
    /// Parses one single action (after `;` and criteria splitting) into a typed contract action.
    pub fn parse(action: &str) -> Option<ContractAction> {
        let s = action.trim();
        if s.is_empty() {
            return None;
        }
        if let Some(rest) = s.strip_prefix("for_window ") {
            let (raw_crit, rhs) = parse_command(rest.trim());
            let criteria = Criteria::parse(raw_crit.as_deref()?)?;
            let parts = split_actions(&rhs);
            if parts.is_empty() {
                return None;
            }
            let mut actions = Vec::with_capacity(parts.len());
            for part in parts {
                let sub = ContractAction::parse(&part)?;
                if matches!(sub, ContractAction::ForWindow { .. } | ContractAction::NoFocus { .. }) {
                    return None;
                }
                actions.push(sub);
            }
            return Some(ContractAction::ForWindow { criteria, actions });
        }
        if let Some(rest) = s.strip_prefix("no_focus ") {
            let (raw_crit, trailing) = parse_command(rest.trim());
            if !trailing.is_empty() {
                return None;
            }
            let criteria = Criteria::parse(raw_crit.as_deref()?)?;
            return Some(ContractAction::NoFocus { criteria });
        }
        if let Some(out) = s.strip_prefix("move container to output ") {
            let name = out.trim();
            return valid_output_name(name).then(|| ContractAction::MoveContainerToOutput(name.to_string()));
        }
        if let Some(out) = s.strip_prefix("move workspace to output ") {
            let name = out.trim();
            return valid_output_name(name).then(|| ContractAction::MoveWorkspaceToOutput(name.to_string()));
        }
        if let Some(out) = s.strip_prefix("focus output ") {
            let name = out.trim();
            return valid_output_name(name).then(|| ContractAction::FocusOutput(name.to_string()));
        }
        if let Some(rest) = s.strip_prefix("pocket_grab ") {
            let (output, path) = parse_pocket_grab(rest)?;
            return Some(ContractAction::PocketGrab { output, path });
        }
        if let Some(rest) = s.strip_prefix("output ") {
            return parse_output_action(rest);
        }
        let mut words = s.split_whitespace();
        match (words.next(), words.next(), words.next()) {
            (Some("move"), Some("scratchpad"), None) => Some(ContractAction::MoveScratchpad),
            (Some("scratchpad"), Some("show"), None) => Some(ContractAction::ScratchpadShow),
            (Some("floating"), Some("enable"), None) => Some(ContractAction::Floating(true)),
            (Some("floating"), Some("disable"), None) => Some(ContractAction::Floating(false)),
            (Some("fullscreen"), Some("enable"), None) => Some(ContractAction::Fullscreen(true)),
            (Some("fullscreen"), Some("disable"), None) => Some(ContractAction::Fullscreen(false)),
            (Some("focus"), None, None) => Some(ContractAction::Focus),
            (Some("kill"), None, None) => Some(ContractAction::Kill),
            _ => None,
        }
    }

    /// Converts a `ForWindow` or `NoFocus` action into a [`DualRule`].
    pub fn into_dual_rule(self) -> Option<DualRule> {
        match self {
            ContractAction::ForWindow { criteria, actions } => Some(DualRule::ForWindow { criteria, actions }),
            ContractAction::NoFocus { criteria } => Some(DualRule::NoFocus { criteria }),
            _ => None,
        }
    }
}

/// Parses `[-o <OUT>] <path>` (the argument tail after `pocket_grab `).
pub fn parse_pocket_grab(rest: &str) -> Option<(Option<String>, String)> {
    let trimmed = rest.trim();
    if trimmed.is_empty() {
        return None;
    }
    if let Some(after_flag) = trimmed.strip_prefix("-o") {
        if after_flag.is_empty() || !after_flag.starts_with(char::is_whitespace) {
            return None;
        }
        let after_flag = after_flag.trim_start();
        let split_at = after_flag.find(char::is_whitespace)?;
        let output = &after_flag[..split_at];
        let path = after_flag[split_at..].trim();
        if !valid_output_name(output) || path.is_empty() {
            return None;
        }
        return Some((Some(output.to_string()), path.to_string()));
    }
    Some((None, trimmed.to_string()))
}

/// Parses a Sway mode argument such as `1920x1080@60.000Hz` or `1280x720@60Hz` into `(width, height, refresh_mhz)`.
pub fn parse_mode_arg(arg: &str) -> Option<(u32, u32, u32)> {
    let (size, refresh) = arg.split_once('@')?;
    let (w, h) = size.split_once('x')?;
    let width: u32 = w.parse().ok()?;
    let height: u32 = h.parse().ok()?;
    if width == 0 || height == 0 {
        return None;
    }
    let hz_str = refresh.strip_suffix("Hz").or_else(|| refresh.strip_suffix("hz"))?;
    let refresh_mhz = if let Some((whole, frac)) = hz_str.split_once('.') {
        let whole_hz: u32 = whole.parse().ok()?;
        if frac.is_empty() || frac.len() > 3 || !frac.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
        let mut padded = frac.to_string();
        while padded.len() < 3 {
            padded.push('0');
        }
        let milli: u32 = padded.parse().ok()?;
        whole_hz.checked_mul(1000)?.checked_add(milli)?
    } else {
        hz_str.parse::<u32>().ok()?.checked_mul(1000)?
    };
    Some((width, height, refresh_mhz))
}

fn parse_output_action(rest: &str) -> Option<ContractAction> {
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
        ["power", "on"] => Some(ContractAction::OutputPower { target, on: true }),
        ["power", "off"] => Some(ContractAction::OutputPower { target, on: false }),
        ["mode", mode] => {
            let OutputTarget::Named(output) = target else { return None };
            let (width, height, refresh_mhz) = parse_mode_arg(mode)?;
            Some(ContractAction::OutputMode { output, width, height, refresh_mhz, custom: false })
        }
        ["mode", "--custom", mode] => {
            let OutputTarget::Named(output) = target else { return None };
            let (width, height, refresh_mhz) = parse_mode_arg(mode)?;
            Some(ContractAction::OutputMode { output, width, height, refresh_mhz, custom: true })
        }
        ["modeline", rest_args @ ..] if !rest_args.is_empty() => {
            let OutputTarget::Named(output) = target else { return None };
            Some(ContractAction::OutputModeline { output, args: rest_args.join(" ") })
        }
        ["enable", "power", "on"] => {
            let OutputTarget::Named(output) = target else { return None };
            Some(ContractAction::OutputEnablePowerOn { output, transform: None })
        }
        ["enable", "power", "on", "transform", deg] => {
            let OutputTarget::Named(output) = target else { return None };
            let t: u32 = deg.parse().ok()?;
            if !matches!(t, 0 | 90 | 180 | 270) {
                return None;
            }
            Some(ContractAction::OutputEnablePowerOn { output, transform: Some(t) })
        }
        _ => None,
    }
}

/// Serializes windows into Sway's `GET_TREE` JSON schema, grouped by output name.
pub fn tree_json(windows: &[WindowRecord]) -> Value {
    tree_json_with_default_output("default", windows)
}

/// Serializes windows into Sway's `GET_TREE` JSON schema, using `default_output` when a window
/// has no output name set.
pub fn tree_json_with_default_output(default_output: &str, windows: &[WindowRecord]) -> Value {
    let mut by_output: BTreeMap<&str, (Vec<Value>, Vec<Value>)> = BTreeMap::new();
    for w in windows {
        let out_name = w.output.as_deref().unwrap_or(default_output);
        let entry = by_output.entry(out_name).or_default();
        let node = window_node_json(w);
        if w.floating {
            entry.1.push(node);
        } else {
            entry.0.push(node);
        }
    }
    if by_output.is_empty() {
        by_output.insert(default_output, (Vec::new(), Vec::new()));
    }
    let output_nodes: Vec<Value> = by_output
        .into_iter()
        .enumerate()
        .map(|(idx, (name, (tiled, floating)))| {
            json!({
                "type": "output",
                "name": name,
                "nodes": [{
                    "type": "workspace",
                    "name": (idx + 1).to_string(),
                    "nodes": tiled,
                    "floating_nodes": floating,
                }],
                "floating_nodes": [],
            })
        })
        .collect();
    json!({
        "type": "root",
        "id": 1,
        "nodes": output_nodes,
        "floating_nodes": [],
    })
}

fn window_node_json(w: &WindowRecord) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("type".into(), json!(if w.floating { "floating_con" } else { "con" }));
    obj.insert("id".into(), json!(w.id));
    obj.insert("app_id".into(), match &w.app_id {
        Some(a) => json!(a),
        None => Value::Null,
    });
    obj.insert("name".into(), json!(w.name));
    obj.insert("pid".into(), match w.pid {
        Some(p) => json!(p),
        None => Value::Null,
    });
    obj.insert("focused".into(), json!(w.focused));
    obj.insert("visible".into(), json!(w.visible));
    if let Some(class) = &w.class {
        obj.insert("window_properties".into(), json!({"class": class}));
    }
    obj.insert("nodes".into(), json!([]));
    obj.insert("floating_nodes".into(), json!([]));
    Value::Object(obj)
}

/// Serializes outputs into Sway's `GET_OUTPUTS` JSON schema.
pub fn outputs_json(outputs: &[OutputRecord]) -> Value {
    Value::Array(
        outputs
            .iter()
            .map(|o| {
                let current_mode = o.current_mode.map(|m| {
                    json!({"width": m.width, "height": m.height, "refresh": m.refresh})
                });
                let modes: Vec<Value> = o
                    .modes
                    .iter()
                    .map(|m| json!({"width": m.width, "height": m.height, "refresh": m.refresh}))
                    .collect();
                json!({
                    "name": o.name,
                    "make": o.make,
                    "model": o.model,
                    "active": o.active,
                    "power": o.power,
                    "dpms": o.power,
                    "transform": o.transform,
                    "scale": o.scale,
                    "rect": {
                        "x": o.rect.x,
                        "y": o.rect.y,
                        "width": o.rect.width,
                        "height": o.rect.height,
                    },
                    "current_mode": current_mode,
                    "modes": modes,
                })
            })
            .collect(),
    )
}

/// Serializes workspaces into Sway's `GET_WORKSPACES` JSON schema.
pub fn workspaces_json(workspaces: &[WorkspaceRecord]) -> Value {
    Value::Array(
        workspaces
            .iter()
            .map(|w| {
                json!({
                    "name": w.name,
                    "focused": w.focused,
                    "output": w.output,
                })
            })
            .collect(),
    )
}

/// Serializes compositor version metadata into Sway's `GET_VERSION` JSON schema.
pub fn version_json(v: &VersionRecord) -> Value {
    json!({
        "major": v.major,
        "minor": v.minor,
        "patch": v.patch,
        "human_readable": v.human_readable,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display_out::{self, Action, Mode};
    use crate::second_screen::{self, Power};
    use crate::sway_ipc_server::{parse_command, split_actions, split_commands};

    fn parse_line(line: &str) -> Vec<(Option<Criteria>, ContractAction)> {
        let mut out = Vec::new();
        for cmd in split_commands(line) {
            let (raw_crit, rhs) = parse_command(&cmd);
            let crit = raw_crit.as_deref().map(|c| Criteria::parse(c).unwrap_or_else(|| panic!("bad criteria: {c}")));
            if crit.is_none() && (rhs.starts_with("for_window ") || rhs.starts_with("no_focus ") || rhs.starts_with("pocket_grab ")) {
                let act = ContractAction::parse(&rhs).unwrap_or_else(|| panic!("failed to parse: {rhs}"));
                out.push((None, act));
            } else {
                for part in split_actions(&rhs) {
                    let act = ContractAction::parse(&part).unwrap_or_else(|| panic!("failed to parse: {part}"));
                    out.push((crit.clone(), act));
                }
            }
        }
        out
    }

    #[test]
    fn roundtrips_all_second_screen_commands() {
        let rules = parse_line(&second_screen::rule_cmd("DSI-1"));
        assert_eq!(
            rules,
            vec![
                (
                    None,
                    ContractAction::ForWindow {
                        criteria: Criteria::AppIdExact("pocket-ui-second".into()),
                        actions: vec![ContractAction::MoveContainerToOutput("DSI-1".into())],
                    }
                ),
                (
                    None,
                    ContractAction::ForWindow {
                        criteria: Criteria::AppIdExact("pocket-ui-second".into()),
                        actions: vec![ContractAction::Fullscreen(true)],
                    }
                ),
                (
                    None,
                    ContractAction::NoFocus {
                        criteria: Criteria::AppIdExact("pocket-ui-second".into()),
                    }
                ),
            ]
        );
        assert!(matches!(rules[0].1.clone().into_dual_rule(), Some(DualRule::ForWindow { .. })));
        assert!(matches!(rules[2].1.clone().into_dual_rule(), Some(DualRule::NoFocus { .. })));

        let main = parse_line(&second_screen::main_cmd("DSI-2"));
        assert_eq!(
            main,
            vec![
                (Some(Criteria::AppIdExact("pocket-ui".into())), ContractAction::MoveContainerToOutput("DSI-2".into())),
                (None, ContractAction::FocusOutput("DSI-2".into())),
            ]
        );

        for (from, to) in [
            (Power::Lit, Power::Off),
            (Power::Off, Power::Lit),
            (Power::Lit, Power::Emulator),
            (Power::Emulator, Power::Lit),
            (Power::Emulator, Power::Off),
        ] {
            for cmd in second_screen::power_cmds("DSI-2", "DSI-1", from, to) {
                let parsed = parse_line(&cmd);
                assert!(!parsed.is_empty(), "empty parse for {cmd}");
            }
        }
    }

    #[test]
    fn roundtrips_all_display_out_sleep_control_and_standalone_commands() {
        let mode = Mode { w: 1920, h: 1080, mhz: 60000 };
        for action in [
            Action::SetMode { output: "DP-1".into(), mode },
            Action::SetCeaMode { output: "DP-1".into(), mode },
            Action::WorkspaceTo("DP-1".into()),
            Action::PanelOff("DSI-1".into()),
            Action::PanelOn { panel: "DSI-1".into(), transform: Some(90) },
            Action::PanelOn { panel: "DSI-1".into(), transform: None },
        ] {
            let cmd = action.sway_command();
            let parsed = parse_line(&cmd);
            assert_eq!(parsed.len(), 1, "{cmd}");
        }

        assert_eq!(
            parse_line("output * power off; output * power on"),
            vec![
                (None, ContractAction::OutputPower { target: OutputTarget::All, on: false }),
                (None, ContractAction::OutputPower { target: OutputTarget::All, on: true }),
            ]
        );

        let rules = parse_line(r#"for_window [app_id="^(?!(pocket-ui|pocket-ui-second|drastic)$).*"] fullscreen enable, focus; for_window [class=".*"] fullscreen enable, focus"#);
        assert_eq!(
            rules,
            vec![
                (
                    None,
                    ContractAction::ForWindow {
                        criteria: Criteria::AppIdNot(vec!["pocket-ui".into(), "pocket-ui-second".into(), "drastic".into()]),
                        actions: vec![ContractAction::Fullscreen(true), ContractAction::Focus],
                    }
                ),
                (
                    None,
                    ContractAction::ForWindow {
                        criteria: Criteria::ClassAny,
                        actions: vec![ContractAction::Fullscreen(true), ContractAction::Focus],
                    }
                ),
            ]
        );

        let azahar = parse_line(r#"[app_id="pocket-ui"] fullscreen disable; [pid=4242] focus; [pid=4242] fullscreen enable; [pid=4242] kill"#);
        assert_eq!(
            azahar,
            vec![
                (Some(Criteria::AppIdExact("pocket-ui".into())), ContractAction::Fullscreen(false)),
                (Some(Criteria::Pid(4242)), ContractAction::Focus),
                (Some(Criteria::Pid(4242)), ContractAction::Fullscreen(true)),
                (Some(Criteria::Pid(4242)), ContractAction::Kill),
            ]
        );

        assert_eq!(
            ContractAction::parse("pocket_grab /tmp/p/frame.png"),
            Some(ContractAction::PocketGrab { output: None, path: "/tmp/p/frame.png".into() })
        );
        assert_eq!(
            ContractAction::parse("pocket_grab -o DSI-2 /tmp/my folder/frame.png"),
            Some(ContractAction::PocketGrab { output: Some("DSI-2".into()), path: "/tmp/my folder/frame.png".into() })
        );
        assert!(ContractAction::parse("pocket_grab -o 'bad;rm' /tmp/f.png").is_none());
        assert!(ContractAction::parse("output bad;name power off").is_none());
        assert!(ContractAction::parse("output DSI-1 enable power on transform 45").is_none());
    }

    #[test]
    fn serializers_match_exact_schemas_expected_by_pocket_ui() {
        let outputs = vec![
            OutputRecord {
                name: "DSI-2".into(),
                make: "Anbernic".into(),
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
                make: "Anbernic".into(),
                model: "Bottom".into(),
                active: true,
                power: false,
                transform: "normal".into(),
                scale: 1.0,
                rect: RectRecord { x: 0, y: 768, width: 1024, height: 768 },
                current_mode: Some(ModeRecord { width: 1024, height: 768, refresh: 60000 }),
                modes: vec![],
            },
        ];
        let outs_bytes = outputs_json(&outputs).to_string().into_bytes();
        let parsed = display_out::parse_outputs(&outs_bytes);
        assert_eq!(parsed.len(), 2);
        assert_eq!((parsed[0].name.as_str(), parsed[0].lit()), ("DSI-2", true));
        assert_eq!((parsed[1].name.as_str(), parsed[1].active, parsed[1].power), ("DSI-1", true, false));

        let ws_bytes = workspaces_json(&[
            WorkspaceRecord { name: "1".into(), focused: false, output: "DSI-1".into() },
            WorkspaceRecord { name: "2".into(), focused: true, output: "DSI-2".into() },
        ])
        .to_string()
        .into_bytes();
        assert_eq!(display_out::focused_output(&ws_bytes).as_deref(), Some("DSI-2"));

        let tree = tree_json(&[
            WindowRecord {
                id: 10,
                app_id: Some("pocket-ui".into()),
                class: None,
                name: "pocket-ui".into(),
                pid: Some(100),
                focused: false,
                visible: true,
                floating: false,
                output: Some("DSI-2".into()),
            },
            WindowRecord {
                id: 20,
                app_id: None,
                class: Some("Dolphin".into()),
                name: "Dolphin 2409 | Game".into(),
                pid: Some(200),
                focused: true,
                visible: true,
                floating: true,
                output: Some("DSI-2".into()),
            },
        ]);
        let tree_str = tree.to_string();
        assert!(tree_str.contains("\"floating_con\""));
        assert!(tree_str.contains("\"Dolphin 2409 | Game\""));

        let ver = version_json(&VersionRecord {
            major: 1,
            minor: 10,
            patch: 0,
            human_readable: "pocket-kwin 0.13.0".into(),
        });
        assert_eq!(ver["major"], 1);
        assert_eq!(ver["human_readable"], "pocket-kwin 0.13.0");
    }
}
