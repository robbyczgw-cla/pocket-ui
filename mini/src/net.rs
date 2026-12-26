//! Wi-Fi as the mini sees it: whether the handheld has a Wi-Fi chip at all (the Mini Flip and the Mini Plus do, the
//! Mini v4 and the first Mini do not) and whether Allium has it up right now. Nothing here opens a socket: with Wi-Fi
//! off the mini only reads a sysfs file now and then.
//!
//! Settings > Wi-Fi switches it the way Allium's own Settings > Wi-Fi does (allium-launcher's `WiFiSettings::set_wifi`,
//! v1.0.2): the `wifi` field of `.allium/state/wifi.json` (every other field kept as it is), then Allium's own script,
//! `.allium/scripts/wifi-off.sh` (stops wpa_supplicant and udhcpc, takes wlan0 down and powers the chip off with
//! `/customer/app/axp_test wifioff`) or `wifi-on.sh` (powers it on, wpa_supplicant, DHCP), and, as Allium does, its
//! SSH, Telnet and FTP scripts after it when those are switched on there. Without `wifi.json` (Wi-Fi never set up in
//! Allium) nothing is switched: the row says to set it up in Allium first.
//!
//!   POCKET_MINI_WIFI=none|off|up   for the host's simulations: no chip, a chip that is off, connected

use std::path::Path;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Wifi {
    /// No Wi-Fi on this handheld: online rows are not shown at all.
    Missing,
    /// A chip, switched off in Allium (or not connected).
    Off,
    Up,
}

fn forced() -> Option<Wifi> {
    match std::env::var("POCKET_MINI_WIFI").as_deref() {
        Ok("none") => Some(Wifi::Missing),
        Ok("off") => Some(Wifi::Off),
        Ok("up") => Some(Wifi::Up),
        _ => None,
    }
}

/// The handheld has a Wi-Fi chip: the Flip (MY285) and the Mini Plus (MY354) by their model, any other by a wlan
/// interface the kernel knows.
pub fn has_chip() -> bool {
    if cfg!(target_arch = "arm") && crate::probe::model().starts_with("MY283") {
        return false;
    }
    if let Some(w) = forced() {
        return w != Wifi::Missing;
    }
    let model = crate::probe::model();
    model.starts_with("MY285") || model.starts_with("MY354") || wlan_names(Path::new("/sys/class/net")).next().is_some()
}

/// Wi-Fi now: up when a wlan interface says so.
pub fn state() -> Wifi {
    if cfg!(target_arch = "arm") && crate::probe::model().starts_with("MY283") {
        return Wifi::Missing;
    }
    if let Some(w) = forced() {
        return w;
    }
    if !has_chip() {
        return Wifi::Missing;
    }
    if up_in(Path::new("/sys/class/net")) { Wifi::Up } else { Wifi::Off }
}

pub fn up() -> bool {
    state() == Wifi::Up
}

fn wlan_names(net: &Path) -> impl Iterator<Item = std::path::PathBuf> {
    std::fs::read_dir(net).into_iter().flatten().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("wlan")).map(|e| e.path())
}

/// A wlan interface under `net` (a /sys/class/net) whose operstate is "up".
fn up_in(net: &Path) -> bool {
    wlan_names(net).any(|p| std::fs::read_to_string(p.join("operstate")).is_ok_and(|s| s.trim() == "up"))
}

/// Allium's Wi-Fi settings file (`ALLIUM_WIFI_SETTINGS`).
pub fn settings_file(allium_base: &Path) -> std::path::PathBuf {
    allium_base.join("state/wifi.json")
}

/// True when Allium's `state/wifi.json` exists on the card (used to show Allium service switches).
pub fn has_allium_wifi_json(allium_base: &Path) -> bool {
    settings_file(allium_base).is_file()
}

/// Allium network services controlled via `.allium/state/wifi.json` and `.allium/scripts/*.sh`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AlliumService {
    Ssh,
    WebFileBrowser,
    Ftp,
}

impl AlliumService {
    /// Key inside `.allium/state/wifi.json`.
    pub fn json_key(self) -> &'static str {
        match self {
            AlliumService::Ssh => "ssh",
            AlliumService::WebFileBrowser => "web_file_browser",
            AlliumService::Ftp => "ftp",
        }
    }

    /// Exact Allium script filename for turning this service on or off.
    pub fn script_name(self, on: bool) -> &'static str {
        match (self, on) {
            (AlliumService::Ssh, true) => "ssh-on.sh",
            (AlliumService::Ssh, false) => "ssh-off.sh",
            (AlliumService::WebFileBrowser, true) => "dufs-on.sh",
            (AlliumService::WebFileBrowser, false) => "dufs-off.sh",
            (AlliumService::Ftp, true) => "ftp-on.sh",
            (AlliumService::Ftp, false) => "ftp-off.sh",
        }
    }
}

/// Current state of an Allium network service from `.allium/state/wifi.json`.
pub fn allium_service(allium_base: &Path, service: AlliumService) -> Option<bool> {
    let text = std::fs::read_to_string(settings_file(allium_base)).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    Some(v.get(service.json_key()).and_then(|w| w.as_bool()).unwrap_or(false))
}

/// Atomically toggles an Allium service in `.allium/state/wifi.json` while keeping every other field intact
/// (`wifi`, `ssid`, `password`, `ntp`, `telnet`, `syncthing`, `scraper`, etc.) and invokes Allium's service script.
/// Never logs passwords.
pub fn set_allium_service(allium_base: &Path, service: AlliumService, on: bool, runner: &dyn Runner) -> Result<(), String> {
    let lock = radio_lock(allium_base)?;
    let file = settings_file(allium_base);
    let text = std::fs::read_to_string(&file).map_err(|_| "set up Wi-Fi in Allium first".to_string())?;
    let mut v: serde_json::Value = serde_json::from_str(&text).map_err(|_| "Allium's wifi.json is not readable".to_string())?;
    let obj = v.as_object_mut().ok_or_else(|| "Allium's wifi.json is not readable".to_string())?;
    obj.insert(service.json_key().into(), serde_json::Value::Bool(on));
    let json = serde_json::to_string(&v).map_err(|e| e.to_string())?;
    crate::wifi_ui::write_wpa_atomic(&file, json.as_bytes()).map_err(|e| format!("wifi.json: {e}"))?;
    let script = allium_base.join("scripts").join(service.script_name(on));
    crate::log(&format!(
        "service: {} switched {} ({})",
        service.json_key(),
        if on { "on" } else { "off" },
        service.script_name(on)
    ));
    runner.run_locked(vec![script], lock);
    Ok(())
}

/// Wi-Fi as Allium's settings have it: Some(on) when Allium has a `wifi.json`, None when Wi-Fi was never set up there.
pub fn allium_switch(allium_base: &Path) -> Option<bool> {
    let text = std::fs::read_to_string(settings_file(allium_base)).ok()?;
    let v: serde_json::Value = serde_json::from_str(&text).ok()?;
    Some(v.get("wifi").and_then(|w| w.as_bool()).unwrap_or(false))
}

pub fn radio_lock(base: &Path) -> Result<crate::core::saves::FlockGuard, String> {
    crate::core::saves::lock_exclusive(&base.join(".mini-radio-lock")).map_err(|_| "Wi-Fi is busy".into())
}

/// What switching asks the handheld to run: Allium's scripts, in order (the host's tests record them).
pub trait Runner {
    /// Starts `scripts` one after the other in the background (they take seconds: `wifi-on.sh` waits for the chip).
    fn run(&self, scripts: Vec<std::path::PathBuf>);
    fn run_locked(&self, scripts: Vec<std::path::PathBuf>, _lock: crate::core::saves::FlockGuard) {
        self.run(scripts);
    }
}

/// The device's runner: one `/bin/sh` that runs the scripts in order, not waited for (a thread reaps it).
pub struct Shell;

impl Runner for Shell {
    fn run_locked(&self, scripts: Vec<std::path::PathBuf>, lock: crate::core::saves::FlockGuard) {
        let _ = std::thread::Builder::new().name("wifi-toggle".into()).stack_size(96 * 1024).spawn(move || {
            run_scripts_sync(&scripts);
            drop(lock);
        });
    }

    fn run(&self, scripts: Vec<std::path::PathBuf>) {
        if scripts.is_empty() {
            return;
        }
        // Each script by its path as a positional argument: no path is ever part of the command text.
        let mut cmd = std::process::Command::new("/bin/sh");
        // As Allium: the services only once the network answered (wait-for-wifi.sh gives up after a minute).
        cmd.arg("-c").arg("for s in \"$@\"; do [ -x \"$s\" ] || continue; \"$s\" >/dev/null 2>&1 || [ \"${s##*/}\" != wait-for-wifi.sh ] || break; done").arg("wifi");
        cmd.args(&scripts).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::null());
        match cmd.spawn() {
            Ok(mut child) => {
                let _ = std::thread::Builder::new().name("wifi-switch".into()).stack_size(32 * 1024).spawn(move || {
                    let _ = child.wait();
                });
            }
            Err(e) => crate::log(&format!("wi-fi: /bin/sh: {e}")),
        }
    }
}

/// Builds the ordered list of Allium Wi-Fi scripts for toggling Wi-Fi `on` or `off`, preserving enabled services.
pub fn allium_scripts(allium_base: &Path, on: bool, telnet: bool, ssh: bool, ftp: bool) -> Vec<std::path::PathBuf> {
    let dir = allium_base.join("scripts");
    let mut scripts = Vec::new();
    if on {
        scripts.push(dir.join("wifi-on.sh"));
        // Allium starts its services once the network answers (wait-for-wifi.sh).
        if telnet || ssh || ftp {
            scripts.push(dir.join("wait-for-wifi.sh"));
        }
        for (want, s) in [(telnet, "telnet-on.sh"), (ssh, "ssh-on.sh"), (ftp, "ftp-on.sh")] {
            if want {
                scripts.push(dir.join(s));
            }
        }
    } else {
        // wifi-off.sh stops Telnet and FTP itself; SSH as Allium's set_wifi does.
        scripts.push(dir.join("wifi-off.sh"));
        if ssh {
            scripts.push(dir.join("ssh-off.sh"));
        }
    }
    scripts
}

/// Bound both execution time and captured output. A daemon can inherit a pipe from
/// its parent, so waiting for EOF (even after the parent exits) can hang indefinitely.
pub(crate) fn run_tool(
    path: &Path,
    args: &[&str],
    timeout: std::time::Duration,
    current: &dyn Fn() -> bool,
) -> Option<String> {
    use std::io::Read;
    use std::os::fd::AsRawFd;
    use std::process::{Command, Stdio};
    use std::time::{Duration, Instant};

    if !current() {
        return None;
    }
    let deadline = Instant::now() + timeout;
    let mut child = Command::new(path).args(args).stdin(Stdio::null())
        .stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let mut pipe = child.stdout.take().unwrap();
    // SAFETY: the pipe owns its descriptor for the duration of the call.
    let ready = unsafe { libc::fcntl(pipe.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK) } >= 0;
    let mut output = Vec::new();
    let mut buf = [0; 4096];
    let mut exited = false;
    while ready && current() && Instant::now() < deadline {
        match pipe.read(&mut buf) {
            Ok(0) => {}
            Ok(n) if output.len() + n <= 256 * 1024 => {
                output.extend_from_slice(&buf[..n]);
                continue;
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {}
            _ => break,
        }
        if exited {
            return Some(String::from_utf8_lossy(&output).into_owned());
        }
        match child.try_wait() {
            Ok(Some(status)) if status.success() => exited = true, // Drain any last bytes.
            Ok(None) => std::thread::sleep(Duration::from_millis(5)),
            _ => break,
        }
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

/// Check the actual radio script's exit status. Optional services may wait a minute
/// for connectivity and must never hold up association or a scan.
pub fn run_scripts_sync(scripts: &[std::path::PathBuf]) -> bool {
    let Some((radio, services)) = scripts.split_first() else { return false };
    if run_tool(radio, &[], std::time::Duration::from_secs(12), &|| true).is_none() {
        return false;
    }
    Shell.run(services.to_vec());
    true
}

/// Updates Allium's `.allium/state/wifi.json` without losing any existing fields (`ssh`, `telnet`, `ftp`, `ntp`, etc.).
/// Credentials stay in the supplicant config.
pub fn sync_allium_wifi_json(allium_base: &Path, on: bool) -> Result<Vec<std::path::PathBuf>, String> {
    let file = settings_file(allium_base);
    let mut v: serde_json::Value = match std::fs::read_to_string(&file) {
        Ok(text) => serde_json::from_str(&text).map_err(|_| "Allium's wifi.json is not readable".to_string())?,
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err("Could not read Wi-Fi settings".into()),
        Err(_) => {
            if !allium_base.is_dir() {
                return Ok(Vec::new());
            }
            if let Some(parent) = file.parent() {
                std::fs::create_dir_all(parent).map_err(|e| format!("wifi.json: {e}"))?;
            }
            serde_json::json!({ "wifi": on })
        }
    };
    let obj = v.as_object_mut().ok_or_else(|| "Allium's wifi.json is not readable".to_string())?;
    obj.insert("wifi".into(), serde_json::Value::Bool(on));
    let flag = |k: &str| obj.get(k).and_then(|x| x.as_bool()).unwrap_or(false);
    let (telnet, ssh, ftp) = (flag("telnet"), flag("ssh"), flag("ftp"));
    let json = serde_json::to_string(&v).map_err(|e| e.to_string())?;
    crate::wifi_ui::write_wpa_atomic(&file, json.as_bytes()).map_err(|e| format!("wifi.json: {e}"))?;
    Ok(allium_scripts(allium_base, on, telnet, ssh, ftp))
}

/// Clears `ssid` and `password` in Allium's `wifi.json` when the forgotten network matches the stored `ssid`,
/// preserving all other keys.
pub fn clear_allium_wifi_ssid(allium_base: &Path, ssid: &str) {
    let file = settings_file(allium_base);
    let Ok(text) = std::fs::read_to_string(&file) else { return };
    let Ok(mut v) = serde_json::from_str::<serde_json::Value>(&text) else { return };
    let Some(obj) = v.as_object_mut() else { return };
    if obj.get("ssid").and_then(|s| s.as_str()) != Some(ssid) {
        return;
    }
    obj.insert("ssid".into(), serde_json::Value::String(String::new()));
    if obj.contains_key("password") {
        obj.insert("password".into(), serde_json::Value::String(String::new()));
    }
    if let Ok(json) = serde_json::to_string(&v) {
        let _ = crate::wifi_ui::write_wpa_atomic(&file, json.as_bytes());
    }
}

/// Switches Wi-Fi on or off as Allium's Settings > Wi-Fi does (see the module): `wifi.json`'s `wifi` written (the
/// rest of the file as it was, written whole and renamed into place), then Allium's scripts. Err: why nothing was
/// switched.
pub fn switch(allium_base: &Path, on: bool, runner: &dyn Runner) -> Result<(), String> {
    let lock = radio_lock(allium_base)?;
    let file = settings_file(allium_base);
    let text = std::fs::read_to_string(&file).map_err(|_| "set up Wi-Fi in Allium first".to_string())?;
    let mut v: serde_json::Value = serde_json::from_str(&text).map_err(|_| "Allium's wifi.json is not readable".to_string())?;
    let obj = v.as_object_mut().ok_or_else(|| "Allium's wifi.json is not readable".to_string())?;
    obj.insert("wifi".into(), serde_json::Value::Bool(on));
    let flag = |k: &str| obj.get(k).and_then(|x| x.as_bool()).unwrap_or(false);
    let (telnet, ssh, ftp) = (flag("telnet"), flag("ssh"), flag("ftp"));
    let json = serde_json::to_string(&v).map_err(|e| e.to_string())?;
    crate::wifi_ui::write_wpa_atomic(&file, json.as_bytes()).map_err(|e| format!("wifi.json: {e}"))?;
    let scripts = allium_scripts(allium_base, on, telnet, ssh, ftp);
    crate::log(&format!("wi-fi: switched {} as Allium does ({})", if on { "on" } else { "off" }, scripts.iter().filter_map(|p| p.file_name()?.to_str()).collect::<Vec<_>>().join(", ")));
    runner.run_locked(scripts, lock);
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Default)]
    struct Record(std::cell::RefCell<Vec<Vec<String>>>);

    impl Runner for Record {
        fn run(&self, scripts: Vec<std::path::PathBuf>) {
            self.0.borrow_mut().push(scripts.iter().map(|p| p.file_name().unwrap().to_string_lossy().into_owned()).collect());
        }
    }

    #[test]
    fn wi_fi_switches_as_allium_does_and_keeps_alliums_other_settings() {
        let d = std::env::temp_dir().join(format!("mini-wifi-switch-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("state")).unwrap();
        let r = Record::default();
        // Never set up in Allium: nothing switched, nothing run.
        assert!(switch(&d, false, &r).is_err());
        assert_eq!(allium_switch(&d), None);
        assert!(r.0.borrow().is_empty());
        // Allium's own file (as serde writes it): only `wifi` changes; SSH on means SSH's script goes with it.
        let before = r#"{"wifi":true,"ssid":"Home","password":"pw","ntp":true,"web_file_browser":false,"telnet":false,"ssh":true,"ftp":false,"syncthing":false,"scraper":false}"#;
        std::fs::write(d.join("state/wifi.json"), before).unwrap();
        assert_eq!(allium_switch(&d), Some(true));
        switch(&d, false, &r).unwrap();
        assert_eq!(allium_switch(&d), Some(false));
        let after: serde_json::Value = serde_json::from_slice(&std::fs::read(d.join("state/wifi.json")).unwrap()).unwrap();
        let mut want: serde_json::Value = serde_json::from_str(before).unwrap();
        want["wifi"] = false.into();
        assert_eq!(after, want, "ssid, password and the services stay as Allium had them");
        assert_eq!(r.0.borrow()[0], ["wifi-off.sh", "ssh-off.sh"]);
        switch(&d, true, &r).unwrap();
        assert_eq!(allium_switch(&d), Some(true));
        assert_eq!(r.0.borrow()[1], ["wifi-on.sh", "wait-for-wifi.sh", "ssh-on.sh"]);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn the_shell_runner_runs_alliums_scripts_in_order() {
        let d = std::env::temp_dir().join(format!("mini-wifi-shell-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        let log = d.join("ran.txt");
        let mut scripts = Vec::new();
        for n in ["one.sh", "two.sh"] {
            let p = d.join(n);
            std::fs::write(&p, format!("#!/bin/sh\necho {n} >> '{}'\n", log.display())).unwrap();
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            scripts.push(p);
        }
        scripts.insert(1, d.join("missing.sh"));
        Shell.run(scripts);
        let t0 = std::time::Instant::now();
        while std::fs::read_to_string(&log).map_or(true, |s| s.lines().count() < 2) && t0.elapsed() < std::time::Duration::from_secs(5) {
            std::thread::sleep(std::time::Duration::from_millis(20));
        }
        assert_eq!(std::fs::read_to_string(&log).unwrap(), "one.sh\ntwo.sh\n", "a missing script is passed over");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn only_a_wlan_that_says_up_is_up() {
        let d = std::env::temp_dir().join(format!("mini-net-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("lo")).unwrap();
        std::fs::write(d.join("lo/operstate"), "unknown\n").unwrap();
        assert!(!up_in(&d), "no wlan at all");
        std::fs::create_dir_all(d.join("wlan0")).unwrap();
        std::fs::write(d.join("wlan0/operstate"), "down\n").unwrap();
        assert!(!up_in(&d), "Wi-Fi switched off");
        std::fs::write(d.join("wlan0/operstate"), "up\n").unwrap();
        assert!(up_in(&d));
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn sync_allium_wifi_json_preserves_services_and_stored_credentials() {
        let d = std::env::temp_dir().join(format!("mini-wifi-sync-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("state")).unwrap();

        // Case 1: wifi.json does not exist yet -> creates minimal {"wifi":true} without inventing unknown keys.
        let scripts = sync_allium_wifi_json(&d, true).unwrap();
        assert_eq!(scripts.iter().map(|p| p.file_name().unwrap().to_str().unwrap()).collect::<Vec<_>>(), vec!["wifi-on.sh"]);
        let v: serde_json::Value = serde_json::from_slice(&std::fs::read(d.join("state/wifi.json")).unwrap()).unwrap();
        assert_eq!(v["wifi"], true);
        assert!(v.get("ssid").is_none() && v.get("password").is_none(), "schema keys not invented if absent: {v}");

        // Case 2: Allium's full wifi.json schema -> only the radio flag changes.
        let full = r#"{"wifi":false,"ssid":"Old","password":"oldpw","ntp":true,"telnet":false,"ssh":true,"ftp":true,"syncthing":true}"#;
        std::fs::write(d.join("state/wifi.json"), full).unwrap();
        let scripts2 = sync_allium_wifi_json(&d, true).unwrap();
        assert_eq!(
            scripts2.iter().map(|p| p.file_name().unwrap().to_str().unwrap()).collect::<Vec<_>>(),
            vec!["wifi-on.sh", "wait-for-wifi.sh", "ssh-on.sh", "ftp-on.sh"]
        );
        let after: serde_json::Value = serde_json::from_slice(&std::fs::read(d.join("state/wifi.json")).unwrap()).unwrap();
        assert_eq!(after["wifi"], true);
        assert_eq!(after["ssid"], "Old");
        assert_eq!(after["password"], "oldpw");
        assert_eq!(after["ssh"], true);
        assert_eq!(after["ftp"], true);
        assert_eq!(after["ntp"], true);
        assert_eq!(after["syncthing"], true);

        // Case 3: Forget matching SSID clears ssid/password while keeping all service flags.
        clear_allium_wifi_ssid(&d, "Old");
        let cleared: serde_json::Value = serde_json::from_slice(&std::fs::read(d.join("state/wifi.json")).unwrap()).unwrap();
        assert_eq!(cleared["ssid"], "");
        assert_eq!(cleared["password"], "");
        assert_eq!(cleared["ssh"], true);
        assert_eq!(cleared["ftp"], true);

        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn allium_service_toggles_preserve_every_other_wifi_json_field_and_run_exact_scripts() {
        let d = std::env::temp_dir().join(format!("mini-wifi-services-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("state")).unwrap();
        let r = Record::default();

        // Without wifi.json: no service state and toggle refuses cleanly.
        assert!(!has_allium_wifi_json(&d));
        assert_eq!(allium_service(&d, AlliumService::Ssh), None);
        assert!(set_allium_service(&d, AlliumService::Ssh, true, &r).is_err());
        assert!(r.0.borrow().is_empty());

        let initial = r#"{"wifi":true,"ssid":"CozyHome","password":"super-secret-pass","ntp":true,"web_file_browser":false,"telnet":true,"ssh":false,"ftp":false,"syncthing":true,"scraper":true,"custom_extra":42}"#;
        std::fs::write(d.join("state/wifi.json"), initial).unwrap();
        assert!(has_allium_wifi_json(&d));

        let cases = [
            (AlliumService::Ssh, "ssh", true, "ssh-on.sh"),
            (AlliumService::WebFileBrowser, "web_file_browser", true, "dufs-on.sh"),
            (AlliumService::Ftp, "ftp", true, "ftp-on.sh"),
            (AlliumService::WebFileBrowser, "web_file_browser", false, "dufs-off.sh"),
            (AlliumService::Ftp, "ftp", false, "ftp-off.sh"),
            (AlliumService::Ssh, "ssh", false, "ssh-off.sh"),
        ];
        let mut expected: serde_json::Value = serde_json::from_str(initial).unwrap();
        for (idx, (svc, key, want, script)) in cases.into_iter().enumerate() {
            set_allium_service(&d, svc, want, &r).unwrap();
            expected[key] = serde_json::Value::Bool(want);
            assert_eq!(allium_service(&d, svc), Some(want));
            let after: serde_json::Value = serde_json::from_slice(&std::fs::read(d.join("state/wifi.json")).unwrap()).unwrap();
            assert_eq!(after, expected, "step {idx} ({key}={want}) must keep all other keys intact");
            assert_eq!(r.0.borrow()[idx], vec![script.to_string()]);
        }
        std::fs::remove_dir_all(&d).unwrap();
    }
}
