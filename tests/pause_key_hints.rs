//! The pause key by the name printed on the handheld, wherever a page names it (on an RG35XX the "Your 4 buttons" card
//! said MENU and the shelf's hint bar under it "HOME Quick settings"). Painted by the real program
//! for each device family: the shelf in the Shelf, Cabinet and Easy looks, Settings › Help & tools › Shortcuts and the
//! pause menu's Shortcuts, in English and German. The word comes from `device::pause_key_for`, as on the card.
//!
//! Needs python3 for the made-up library and, on Linux without a compositor, for scripts/wayland-stub.py.
use std::path::PathBuf;
use std::process::Command;
include!("common/root.rs");
struct Stub(std::process::Child);
impl Drop for Stub {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// (device, the word printed on its pause key)
const FAMILIES: &[(&str, &str)] = &[("rg35xx-plus", "MENU"), ("rgcubexx", "MENU"), ("r36s", "FN"), ("rg353v", "F"), ("rgb30", "R3"), ("miniv2", "HOME")];

/// (look, snapshot state): the pages that name the pause key.
const PAGES: &[(&str, &str)] = &[("shelf", "home"), ("cabinet", "home"), ("big", "home"), ("shelf", "settings:shortcuts"), ("shelf", "shortcuts")];

#[test]
fn every_page_names_the_pause_key_printed_on_the_handheld() {
    let tmp_guard = tempfile::Builder::new().prefix("pui-pausekey-").tempdir().unwrap();
    let tmp = tmp_guard.path().to_path_buf();
    let status = Command::new("python3").env("POCKETUI_MOCK_NOW", FIXTURE_NOW)
        .args(["-I", &format!("{ROOT}/scripts/curator-fake-library.py"), tmp.to_str().unwrap(), "dark"])
        .stdout(std::process::Stdio::null()).status().expect("python3 for scripts/curator-fake-library.py");
    assert!(status.success());
    let socket = tmp.join("wl");
    let _stub = (cfg!(target_os = "linux") && std::env::var_os("WAYLAND_DISPLAY").is_none_or(|w| w.is_empty())).then(|| {
        let child = Command::new("python3").args(["-I", &format!("{ROOT}/scripts/wayland-stub.py"), socket.to_str().unwrap()]).spawn().expect("python3");
        test_clock::wait_for(|| socket.exists(), std::time::Duration::from_secs(2), "Wayland stub listening");
        Stub(child)
    });
    let bin: PathBuf = env!("CARGO_BIN_EXE_pocket-ui").into();
    // A first look at the shelf shows a one-time note over its hint bar ("Open means your moment is waiting",
    // tests/hint_bar.rs): told already (`first_game::tell_open_case_once`'s mark), so every page shows its bar.
    std::fs::write(tmp.join("data/open-case-told"), b"").unwrap();
    let mut failed = Vec::new();
    let mut i = 0;
    for &(device, key) in FAMILIES {
        for &(look, state) in PAGES {
            for lang in ["en", "de"] {
                i += 1;
                // The made-up library's own settings, its look changed (as tests/text_fit_05.rs does).
                let data = tmp.join("data");
                let path = data.join("settings.json");
                let mut settings: serde_json::Value = serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
                settings["theme"] = look.into();
                std::fs::write(&path, serde_json::to_vec(&settings).unwrap()).unwrap();
                let (png, seen) = (tmp.join(format!("{i}.png")), tmp.join(format!("{i}.txt")));
                let mut cmd = Command::new(&bin);
                if socket.exists() {
                    cmd.env("WAYLAND_DISPLAY", &socket).env_remove("SWAYSOCK");
                }
                let out = cmd.args(["--snapshot", state, png.to_str().unwrap()])
                    .env("POCKETUI_DEVICE", device).env("POCKETUI_SNAPSHOT_FROZEN", "1")
                    .env("POCKETUI_MOCK", "1").env("POCKETUI_MOCK_NOW", FIXTURE_NOW).env("POCKETUI_LANG", lang)
                    .env("POCKETUI_ES_SYSTEMS", tmp.join("es_systems.cfg")).env("POCKETUI_DATA", &data)
                    .env("POCKETUI_VISIBLE_TEXT", &seen)
                    .output().expect("run pocket-ui");
                let name = format!("{device} {look} {state} {lang}");
                if !out.status.success() {
                    failed.push(format!("{name}: did not render: {}", String::from_utf8_lossy(&out.stderr)));
                    continue;
                }
                let said = std::fs::read_to_string(&seen).unwrap_or_default();
                // The key itself, or a chord that starts with it ("MENU + R1").
                let named = said.lines().map(str::trim).any(|l| l == key || l.starts_with(&format!("{key} +")));
                if !named {
                    failed.push(format!("{name}: {key} not on the page: {said}"));
                }
                if key != "HOME" && said.lines().any(|l| l.split(|c: char| !c.is_alphanumeric()).any(|w| w == "HOME")) {
                    failed.push(format!("{name}: HOME on a handheld whose key says {key}: {said}"));
                }
            }
        }
    }
    assert!(failed.is_empty(), "{}", failed.join("\n"));
}
