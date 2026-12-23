//! End-to-end protocol contract tests against the compiled `pocket-kwin` binary over a real
//! Unix domain socket (`SWAYSOCK`), using `--backend fake --fake-ctl <ctl>`.
#![cfg(target_os = "linux")]

use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::unix::net::UnixStream;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use pocket_ui::control::ipc;
use pocket_ui::display_out;
use pocket_ui::second_screen::{self, Power};
use pocket_ui::sway_ipc_server::{
    encode_frame, EVENT_OUTPUT, GET_OUTPUTS, GET_TREE, GET_VERSION, GET_WORKSPACES, HEADER_LEN,
    MAGIC, MAX_PAYLOAD_LEN, OUTPUT_EVENT_PAYLOAD, RUN_COMMAND, SUBSCRIBE,
};
use serde_json::{json, Value};

const BIN: &str = env!("CARGO_BIN_EXE_pocket-kwin");

struct RunningBridge {
    child: Child,
    sock: PathBuf,
    ctl: PathBuf,
    _dir: tempfile::TempDir,
}

impl RunningBridge {
    fn spawn() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let sock = dir.path().join("sway-ipc.sock");
        let ctl = dir.path().join("fake-ctl.sock");
        let child = Command::new(BIN)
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

        let deadline = Instant::now() + Duration::from_secs(5);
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
        panic!("pocket-kwin did not become ready on {} within 5 s", sock.display());
    }

    fn req(&self, kind: u32, payload: &str) -> Vec<u8> {
        ipc::request_at(&self.sock, kind, payload, Duration::from_secs(3))
            .unwrap_or_else(|e| panic!("IPC request kind={kind} payload={payload:?} failed: {e}"))
    }

    fn run_cmd(&self, cmd: &str) -> Vec<u8> {
        self.req(RUN_COMMAND, cmd)
    }

    fn ctl(&self, op: Value) -> Value {
        let mut stream = UnixStream::connect(&self.ctl).expect("connect fake-ctl");
        stream
            .set_read_timeout(Some(Duration::from_secs(3)))
            .unwrap();
        stream
            .set_write_timeout(Some(Duration::from_secs(3)))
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

    fn wait_tree(&self, pred: impl Fn(&Value) -> bool) -> Value {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            let tree: Value = serde_json::from_slice(&self.req(GET_TREE, "")).unwrap();
            if pred(&tree) {
                return tree;
            }
            assert!(
                Instant::now() < deadline,
                "timed out waiting for tree condition; last tree: {tree}"
            );
            std::thread::sleep(Duration::from_millis(15));
        }
    }

    fn stop_with_sigterm(mut self) -> (std::process::ExitStatus, PathBuf, PathBuf) {
        let pid = self.child.id() as libc::pid_t;
        // SAFETY: sending SIGTERM to our own spawned child process.
        unsafe { libc::kill(pid, libc::SIGTERM) };
        let deadline = Instant::now() + Duration::from_secs(5);
        let status = loop {
            if let Some(st) = self.child.try_wait().unwrap() {
                break st;
            }
            assert!(Instant::now() < deadline, "pocket-kwin did not exit after SIGTERM");
            std::thread::sleep(Duration::from_millis(15));
        };
        (status, self.sock.clone(), self.ctl.clone())
    }
}

impl Drop for RunningBridge {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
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

fn read_png_first_pixel(path: &Path) -> [u8; 4] {
    let decoder = png::Decoder::new(File::open(path).unwrap());
    let mut reader = decoder.read_info().unwrap();
    let mut buf = vec![0u8; reader.output_buffer_size()];
    let info = reader.next_frame(&mut buf).unwrap();
    assert_eq!((info.width, info.height), (4, 4));
    [buf[0], buf[1], buf[2], buf[3]]
}

#[test]
fn all_six_ipc_message_types_tree_and_version_contract() {
    let bridge = RunningBridge::spawn();

    // 1. GET_VERSION
    let ver: Value = serde_json::from_slice(&bridge.req(GET_VERSION, "")).unwrap();
    assert_eq!(ver["major"], 1);
    assert!(ver["human_readable"]
        .as_str()
        .is_some_and(|s| s.starts_with("pocket-kwin ") && s.contains("(fake)")));

    // 2. GET_OUTPUTS
    let outs_bytes = bridge.req(GET_OUTPUTS, "");
    let outs = display_out::parse_outputs(&outs_bytes);
    assert_eq!(outs.len(), 2);
    assert_eq!(outs[0].name, "DSI-2");
    assert_eq!(outs[1].name, "DSI-1");
    assert!(outs[0].lit() && outs[1].lit());

    // 3. GET_WORKSPACES
    let ws_bytes = bridge.req(GET_WORKSPACES, "");
    assert_eq!(display_out::focused_output(&ws_bytes).as_deref(), Some("DSI-2"));

    // 4. GET_TREE with Wayland + XWayland + standalone emulator windows
    bridge.ctl(json!({
        "op": "add_window", "uuid": "u-ui", "app_id": "pocket-ui", "title": "pocket-ui",
        "pid": 100, "active": true, "fullscreen": true, "output": "DSI-2"
    }));
    bridge.ctl(json!({
        "op": "add_window", "uuid": "u-dolphin", "app_id": null, "class": "Dolphin",
        "title": "Dolphin 2409 | Super Mario Sunshine", "pid": 300, "active": false, "output": "DSI-2"
    }));
    bridge.ctl(json!({
        "op": "add_window", "uuid": "u-azahar", "app_id": "azahar",
        "title": "Azahar 2120 | Link Between Worlds", "pid": 400, "active": false, "output": "DSI-2"
    }));

    let tree = bridge.wait_tree(|t| {
        find_tree_node(t, &|n| n["pid"] == 400).is_some()
            && find_tree_node(t, &|n| n["pid"] == 300).is_some()
    });
    let ui_node = find_tree_node(&tree, &|n| n["app_id"] == "pocket-ui").unwrap();
    assert_eq!(ui_node["focused"], true);
    assert!(ui_node["id"].as_i64().unwrap() >= 100);

    let dolphin = find_tree_node(&tree, &|n| n["pid"] == 300).unwrap();
    assert_eq!(dolphin["window_properties"]["class"], "Dolphin");
    assert!(dolphin["name"].as_str().unwrap().starts_with("Dolphin"));

    let azahar = find_tree_node(&tree, &|n| n["pid"] == 400).unwrap();
    assert!(azahar["name"].as_str().unwrap().contains(" | "));
}

#[test]
fn run_command_focus_negation_pid_kill_and_error_handling() {
    let bridge = RunningBridge::spawn();

    bridge.ctl(json!({
        "op": "add_window", "uuid": "u-ui", "app_id": "pocket-ui", "title": "pocket-ui",
        "pid": 100, "active": true, "fullscreen": true, "output": "DSI-2"
    }));
    bridge.ctl(json!({
        "op": "add_window", "uuid": "u-azahar", "app_id": "azahar",
        "title": "Azahar | Game", "pid": 400, "active": false, "fullscreen": false, "output": "DSI-2"
    }));
    bridge.wait_tree(|t| find_tree_node(t, &|n| n["pid"] == 400).is_some());

    // Install two-screen negation rule excluding pocket-ui, pocket-ui-second, and drastic.
    let rules = r#"for_window [app_id="^(?!(pocket-ui|pocket-ui-second|drastic)$).*"] fullscreen enable, focus; for_window [class=".*"] fullscreen enable, focus"#;
    assert!(ipc::all_succeeded(&bridge.run_cmd(rules)));

    // Newly mapped normal game auto-fullscreens and takes focus; drastic stays unforced.
    bridge.ctl(json!({
        "op": "add_window", "uuid": "u-mgba", "app_id": "mgba",
        "title": "mGBA", "pid": 500, "active": false, "fullscreen": false, "output": "DSI-2"
    }));
    bridge.wait_tree(|t| {
        find_tree_node(t, &|n| n["app_id"] == "mgba" && n["focused"] == true).is_some()
    });
    let snap = bridge.ctl(json!({"op": "snapshot"}));
    let mgba_snap = snap["windows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["uuid"] == "u-mgba")
        .unwrap();
    assert_eq!(mgba_snap["fullscreen"], true);

    bridge.ctl(json!({
        "op": "add_window", "uuid": "u-drastic", "app_id": "drastic",
        "title": "DraStic", "pid": 600, "active": false, "fullscreen": false, "output": "DSI-2"
    }));
    bridge.wait_tree(|t| find_tree_node(t, &|n| n["app_id"] == "drastic").is_some());
    let snap = bridge.ctl(json!({"op": "snapshot"}));
    let drastic_snap = snap["windows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["uuid"] == "u-drastic")
        .unwrap();
    assert_eq!(drastic_snap["fullscreen"], false, "negation rule must exclude drastic");

    // Focus Azahar via pid=400 (standalone.rs pattern).
    assert!(ipc::all_succeeded(&bridge.run_cmd(
        r#"[app_id="pocket-ui"] fullscreen disable; [pid=400] focus; [pid=400] fullscreen enable"#
    )));
    bridge.wait_tree(|t| {
        find_tree_node(t, &|n| n["pid"] == 400 && n["focused"] == true).is_some()
    });

    // Show UI via exact control::show_ui_cmd pattern (including class=".*" matching 0 X11 windows).
    assert!(ipc::all_succeeded(&bridge.run_cmd(
        r#"[app_id="^(?!pocket-ui(-second)?$).*"] fullscreen disable; [class=".*"] fullscreen disable; [app_id="pocket-ui"] focus; [app_id="pocket-ui"] fullscreen enable"#
    )));
    bridge.wait_tree(|t| {
        find_tree_node(t, &|n| n["app_id"] == "pocket-ui" && n["focused"] == true).is_some()
    });

    // Kill by pid (multi-pid sequence as azahar::close_windows emits).
    assert!(ipc::all_succeeded(&bridge.run_cmd("[pid=400] kill; [pid=99999] kill")));
    bridge.wait_tree(|t| find_tree_node(t, &|n| n["pid"] == 400).is_none());

    // Kill by con_id.
    let tree: Value = serde_json::from_slice(&bridge.req(GET_TREE, "")).unwrap();
    let mgba_con = find_tree_node(&tree, &|n| n["app_id"] == "mgba").unwrap()["id"]
        .as_i64()
        .unwrap();
    assert!(ipc::all_succeeded(&bridge.run_cmd(&format!("[con_id={mgba_con}] kill"))));
    bridge.wait_tree(|t| find_tree_node(t, &|n| n["app_id"] == "mgba").is_none());

    // Invalid criteria and unsafe output names must fail cleanly.
    assert!(!ipc::all_succeeded(&bridge.run_cmd("[pid=notanumber] kill")));
    assert!(!ipc::all_succeeded(&bridge.run_cmd("[unclosed focus")));
    assert!(!ipc::all_succeeded(&bridge.run_cmd("output bad;name power off")));
    assert!(!ipc::all_succeeded(&bridge.run_cmd("output NO-SUCH-OUT power off")));
}

#[test]
fn dual_screen_placement_no_focus_dpms_scratchpad_and_pocket_grab() {
    let bridge = RunningBridge::spawn();

    bridge.ctl(json!({
        "op": "add_window", "uuid": "u-ui", "app_id": "pocket-ui", "title": "pocket-ui",
        "pid": 100, "active": true, "fullscreen": true, "output": "DSI-1"
    }));
    bridge.wait_tree(|t| find_tree_node(t, &|n| n["app_id"] == "pocket-ui").is_some());

    // Install second-screen placement rules twice (reconnect dedup) + main_cmd.
    let rules = second_screen::rule_cmd("DSI-1");
    assert!(ipc::all_succeeded(&bridge.run_cmd(&rules)));
    assert!(ipc::all_succeeded(&bridge.run_cmd(&rules)));
    assert!(ipc::all_succeeded(&bridge.run_cmd(&second_screen::main_cmd("DSI-2"))));

    // Map pocket-ui-second on wrong output with active=true -> bridge must move to DSI-1,
    // set fullscreen, keep no_focus, and restore focus to pocket-ui on DSI-2.
    bridge.ctl(json!({
        "op": "add_window", "uuid": "u-sec", "app_id": "pocket-ui-second",
        "title": "pocket-ui game info", "pid": 100, "active": true, "fullscreen": false, "output": "DSI-2"
    }));
    let tree = bridge.wait_tree(|t| {
        find_tree_node(t, &|n| n["app_id"] == "pocket-ui-second" && n["focused"] == false)
            .is_some()
            && find_tree_node(t, &|n| n["app_id"] == "pocket-ui" && n["focused"] == true).is_some()
    });
    assert_eq!(
        find_tree_node(&tree, &|n| n["app_id"] == "pocket-ui-second").unwrap()["visible"],
        true
    );

    let snap = bridge.ctl(json!({"op": "snapshot"}));
    let sec_snap = snap["windows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["uuid"] == "u-sec")
        .unwrap();
    assert_eq!(sec_snap["output"], "DSI-1");
    assert_eq!(sec_snap["fullscreen"], true);
    assert_eq!(sec_snap["active"], false);

    // Dual-screen Power::Emulator transition + repeated move scratchpad idempotency.
    for cmd in second_screen::power_cmds("DSI-2", "DSI-1", Power::Lit, Power::Emulator) {
        assert!(ipc::all_succeeded(&bridge.run_cmd(&cmd)), "failed cmd: {cmd}");
    }
    assert!(ipc::all_succeeded(
        &bridge.run_cmd(r#"[app_id="pocket-ui-second"] move scratchpad"#)
    ));
    let tree = bridge.wait_tree(|t| {
        find_tree_node(t, &|n| n["app_id"] == "pocket-ui-second" && n["visible"] == false)
            .is_some()
    });
    assert_eq!(
        find_tree_node(&tree, &|n| n["app_id"] == "pocket-ui").unwrap()["focused"],
        true
    );

    // Restore from Power::Emulator -> Power::Lit without stealing focus from pocket-ui.
    for cmd in second_screen::power_cmds("DSI-2", "DSI-1", Power::Emulator, Power::Lit) {
        assert!(ipc::all_succeeded(&bridge.run_cmd(&cmd)), "failed cmd: {cmd}");
    }
    let tree = bridge.wait_tree(|t| {
        find_tree_node(t, &|n| n["app_id"] == "pocket-ui-second" && n["visible"] == true).is_some()
    });
    assert_eq!(
        find_tree_node(&tree, &|n| n["app_id"] == "pocket-ui").unwrap()["focused"],
        true,
        "restoring second screen must keep focus on pocket-ui"
    );

    // Output power & dpms commands (named and wildcard).
    assert!(ipc::all_succeeded(&bridge.run_cmd("output DSI-1 power off")));
    let outs = display_out::parse_outputs(&bridge.req(GET_OUTPUTS, ""));
    assert!(outs.iter().find(|o| o.name == "DSI-2").unwrap().power);
    assert!(!outs.iter().find(|o| o.name == "DSI-1").unwrap().power);

    assert!(ipc::all_succeeded(&bridge.run_cmd("output DSI-1 dpms on")));
    assert!(ipc::all_succeeded(&bridge.run_cmd("output * dpms off")));
    let outs = display_out::parse_outputs(&bridge.req(GET_OUTPUTS, ""));
    assert!(outs.iter().all(|o| !o.power));

    assert!(ipc::all_succeeded(&bridge.run_cmd("output * power on")));
    assert!(ipc::all_succeeded(&bridge.run_cmd("output DSI-1 mode 1280x720@60.000Hz")));
    assert!(ipc::all_succeeded(
        &bridge.run_cmd("output DSI-1 enable power on transform 90")
    ));
    assert!(ipc::all_succeeded(&bridge.run_cmd("move workspace to output DSI-1")));
    assert_eq!(
        display_out::focused_output(&bridge.req(GET_WORKSPACES, "")).as_deref(),
        Some("DSI-1")
    );

    let outs_json: Value = serde_json::from_slice(&bridge.req(GET_OUTPUTS, "")).unwrap();
    let dsi1 = outs_json
        .as_array()
        .unwrap()
        .iter()
        .find(|o| o["name"] == "DSI-1")
        .unwrap();
    assert_eq!(dsi1["transform"], "90");
    assert_eq!(dsi1["current_mode"]["width"], 1280);
    assert_eq!(dsi1["current_mode"]["height"], 720);

    // pocket_grab (both named output BGRA->RGBA and active window RGBA) + invalid output failure.
    let shot_dir = tempfile::tempdir().unwrap();
    let out_png = shot_dir.path().join("top.png");
    let win_png = shot_dir.path().join("active.png");
    let bad_png = shot_dir.path().join("bad.png");

    assert!(ipc::all_succeeded(
        &bridge.run_cmd(&format!("pocket_grab -o DSI-2 {}", out_png.display()))
    ));
    assert!(ipc::all_succeeded(
        &bridge.run_cmd(&format!("pocket_grab {}", win_png.display()))
    ));
    assert!(!ipc::all_succeeded(
        &bridge.run_cmd(&format!("pocket_grab -o NO-SUCH-OUT {}", bad_png.display()))
    ));
    assert!(!bad_png.exists());
    assert_eq!(
        read_png_first_pixel(&out_png),
        [220, 40, 20, 255],
        "BGRA QImage must swap red and blue cleanly"
    );
    assert_eq!(
        read_png_first_pixel(&win_png),
        [20, 60, 230, 255],
        "RGBA QImage must keep red and blue untouched"
    );
}

#[test]
fn subscribe_live_hotplug_oversize_rejection_and_sigterm_cleanup() {
    let bridge = RunningBridge::spawn();

    // 1. SUBSCRIBE ["output"] + live hotplug EVENT_OUTPUT push
    let mut sub = UnixStream::connect(&bridge.sock).unwrap();
    sub.set_read_timeout(Some(Duration::from_secs(3))).unwrap();
    sub.write_all(&encode_frame(SUBSCRIBE, br#"["output"]"#))
        .unwrap();
    let (reply_kind, reply_body) = read_frame(&mut sub);
    assert_eq!(reply_kind, SUBSCRIBE);
    assert_eq!(
        serde_json::from_slice::<Value>(&reply_body).unwrap()["success"],
        true
    );

    // Hotplug DP-1 -> must receive EVENT_OUTPUT immediately and see DP-1 in GET_OUTPUTS.
    bridge.ctl(json!({
        "op": "add_output", "name": "DP-1", "width": 1920, "height": 1080, "refresh": 60000
    }));
    let (ev_kind, ev_body) = read_frame(&mut sub);
    assert_eq!(ev_kind, EVENT_OUTPUT);
    assert_eq!(ev_body, OUTPUT_EVENT_PAYLOAD);
    let outs = display_out::parse_outputs(&bridge.req(GET_OUTPUTS, ""));
    assert!(outs.iter().any(|o| o.name == "DP-1"));

    // Unplug DP-1 -> must receive second EVENT_OUTPUT and drop DP-1.
    bridge.ctl(json!({"op": "remove_output", "name": "DP-1"}));
    let (ev_kind2, _) = read_frame(&mut sub);
    assert_eq!(ev_kind2, EVENT_OUTPUT);
    let outs = display_out::parse_outputs(&bridge.req(GET_OUTPUTS, ""));
    assert!(!outs.iter().any(|o| o.name == "DP-1"));
    drop(sub);

    // 2. Oversized frame (> 1 MiB) and bad magic must be rejected cleanly without affecting bridge health.
    let mut bad_size = UnixStream::connect(&bridge.sock).unwrap();
    bad_size
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    let mut oversize_hdr = Vec::with_capacity(HEADER_LEN);
    oversize_hdr.extend_from_slice(MAGIC);
    oversize_hdr.extend_from_slice(&((MAX_PAYLOAD_LEN as u32) + 1).to_ne_bytes());
    oversize_hdr.extend_from_slice(&RUN_COMMAND.to_ne_bytes());
    bad_size.write_all(&oversize_hdr).unwrap();
    let mut probe = [0u8; 16];
    let n = bad_size.read(&mut probe).unwrap_or(0);
    assert_eq!(n, 0, "oversized frame (> 1 MiB) must close the offending connection");

    let mut bad_magic = UnixStream::connect(&bridge.sock).unwrap();
    bad_magic
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();
    bad_magic.write_all(b"BADMAG00000000").unwrap();
    let n = bad_magic.read(&mut probe).unwrap_or(0);
    assert_eq!(n, 0, "bad magic must close the offending connection");

    // Bridge stays healthy for subsequent clients.
    let ver: Value = serde_json::from_slice(&bridge.req(GET_VERSION, "")).unwrap();
    assert_eq!(ver["major"], 1);

    // 3. Clean SIGTERM shutdown & socket cleanup.
    let (status, sock_path, ctl_path) = bridge.stop_with_sigterm();
    assert!(status.success(), "SIGTERM must exit cleanly with 0, got {status}");
    assert!(!sock_path.exists(), "SWAYSOCK must be removed on SIGTERM");
    assert!(!ctl_path.exists(), "fake control socket must be removed on SIGTERM");
}

#[test]
fn reconnect_fault_recovery_truncated_disconnect_and_cli_version() {
    // CLI --version smoke test.
    let out = Command::new(BIN).arg("--version").output().unwrap();
    assert!(out.status.success());
    assert!(String::from_utf8_lossy(&out.stdout).starts_with("pocket-kwin "));

    let bridge = RunningBridge::spawn();
    bridge.ctl(json!({
        "op": "add_window", "uuid": "u-ui", "app_id": "pocket-ui", "title": "pocket-ui",
        "pid": 100, "active": true, "fullscreen": true, "output": "DSI-2"
    }));
    bridge.wait_tree(|t| find_tree_node(t, &|n| n["app_id"] == "pocket-ui").is_some());

    // Abrupt truncated frame + EOF must close that peer cleanly without harming the bridge.
    let mut trunc = UnixStream::connect(&bridge.sock).unwrap();
    let frame = encode_frame(RUN_COMMAND, b"output DSI-1 power off");
    trunc.write_all(&frame[..frame.len() - 5]).unwrap();
    drop(trunc);

    // Bridge still reports DSI-1 powered on (truncated command was NOT executed).
    let outs = display_out::parse_outputs(&bridge.req(GET_OUTPUTS, ""));
    assert!(outs.iter().find(|o| o.name == "DSI-1").unwrap().power);

    // Simulated power-write failure followed by clean retry.
    assert!(ipc::all_succeeded(&bridge.run_cmd("output DSI-1 power off")));
    bridge.ctl(json!({"op": "fail_next_power", "fail": true}));
    assert!(!ipc::all_succeeded(&bridge.run_cmd("output DSI-1 power on")));
    assert!(ipc::all_succeeded(&bridge.run_cmd("output DSI-1 power on")));
    let outs = display_out::parse_outputs(&bridge.req(GET_OUTPUTS, ""));
    assert!(outs.iter().find(|o| o.name == "DSI-1").unwrap().power);

    // Output loss + reconnect keeps rules active without losing no_focus enforcement.
    assert!(ipc::all_succeeded(&bridge.run_cmd(&second_screen::rule_cmd("DSI-1"))));
    bridge.ctl(json!({"op": "remove_output", "name": "DSI-1"}));
    bridge.ctl(json!({
        "op": "add_output", "name": "DSI-1", "width": 1024, "height": 768, "refresh": 60000
    }));
    assert!(ipc::all_succeeded(&bridge.run_cmd(&second_screen::rule_cmd("DSI-1"))));
    bridge.ctl(json!({
        "op": "add_window", "uuid": "u-sec-2", "app_id": "pocket-ui-second",
        "title": "pocket-ui game info", "pid": 100, "active": true, "output": "DSI-2"
    }));
    bridge.wait_tree(|t| {
        find_tree_node(t, &|n| n["app_id"] == "pocket-ui-second" && n["focused"] == false)
            .is_some()
            && find_tree_node(t, &|n| n["app_id"] == "pocket-ui" && n["focused"] == true).is_some()
    });
    let snap = bridge.ctl(json!({"op": "snapshot"}));
    let sec = snap["windows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|w| w["uuid"] == "u-sec-2")
        .unwrap();
    assert_eq!(sec["output"], "DSI-1");
}
