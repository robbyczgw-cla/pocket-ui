//! Allium's own switches that Settings shows beside the mini's: the screen's brightness, the clock set over Wi-Fi and
//! the sleep timer, each read and written where Allium keeps it (v1.0.2), so Allium's own Settings show the same.
//! And what Settings > About says: the card's free space and the memory pocket-ui mini uses.
//!
//! - **Brightness:** the backlight's PWM duty cycle, 0 to 100 as Allium counts it (`screen::set_brightness`, never
//!   under 3), shown as 1 to 10. alliumd keeps its own value in memory and writes it to `state/alliumd.json` at power
//!   off, so a level chosen here is set again at the first start after power on, unless Allium's own MENU + Up and
//!   Down changed it meanwhile (then Allium's stays).
//! - **Clock:** the `ntp` field of `state/wifi.json` (every other field kept), and Allium's `scripts/ntp-sync.sh`
//!   (waits for Wi-Fi, asks pool.ntp.org, writes the hardware clock) when it is switched on, as Allium's
//!   `WiFiSettings::toggle_ntp` does. Allium syncs at every start while it is on.
//! - **Sleep:** `auto_sleep_duration_minutes` of `state/power.json` (0: never). alliumd reads it at its start: the new
//!   time counts from the next power on, as Allium's own row says.
//!
//!   POCKET_MINI_PWM=<file>   the duty cycle file (the host's simulations)

use std::path::{Path, PathBuf};

/// The backlight's duty cycle file: `POCKET_MINI_PWM`, else the PWM Allium writes.
pub fn duty_file() -> Option<PathBuf> {
    if let Some(p) = std::env::var_os("POCKET_MINI_PWM") {
        return Some(PathBuf::from(p));
    }
    ["/sys/class/pwm/pwmchip0/pwm0/duty_cycle", "/sys/devices/soc0/soc/1f003400.pwm/pwm/pwmchip0/pwm0/duty_cycle"].iter().map(PathBuf::from).find(|p| p.exists())
}

/// The level 1 to 10 of a duty cycle (Allium's MENU + Up and Down go in fives: 45 is 5).
pub fn level_of(duty: u32) -> u8 {
    ((duty + 5) / 10).clamp(1, 10) as u8
}

/// The duty cycle for a level, as Allium writes it (at least 3: the screen never goes dark).
pub fn duty_of(level: u8) -> u32 {
    (u32::from(level.clamp(1, 10)) * 10).max(3)
}

/// The brightness now (1 to 10); None where there is no backlight to set.
pub fn level(file: &Path) -> Option<u8> {
    std::fs::read_to_string(file).ok()?.trim().parse::<u32>().ok().map(level_of)
}

/// Sets the level now. Err: why not (no such file, not allowed).
pub fn set_level(file: &Path, level: u8) -> Result<(), String> {
    std::fs::write(file, duty_of(level).to_string()).map_err(|e| e.to_string())
}

/// alliumd's own brightness as it saved it last (at power off).
pub fn allium_brightness(allium_base: &Path) -> Option<u32> {
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(allium_base.join("state/alliumd.json")).ok()?).ok()?;
    v.get("brightness")?.as_u64().map(|b| b as u32)
}

/// The level chosen in Settings, set again at the first start after power on (see the module). `chosen`: the level
/// and alliumd's own value when it was chosen; `marker`: a file in the handheld's /tmp, gone at power off. Some(level)
/// when it was set now; the chosen level is dropped (`keep` false) when alliumd's value changed since (Allium's MENU +
/// Up and Down were used: the player's latest choice is Allium's).
pub fn after_power_on(chosen: Option<(u8, Option<u32>)>, allium_base: &Path, file: &Path, marker: &Path) -> (Option<u8>, bool) {
    let Some((level, seen)) = chosen else { return (None, true) };
    if marker.exists() {
        return (None, true);
    }
    let _ = std::fs::write(marker, b"");
    if allium_brightness(allium_base) != seen {
        return (None, false);
    }
    match set_level(file, level) {
        Ok(()) => (Some(level), true),
        Err(e) => {
            crate::log(&format!("brightness {level} not set again: {e}"));
            (None, true)
        }
    }
}

/// Allium's clock switch: Some(on) when Allium has a `wifi.json`, None when Wi-Fi was never set up there.
pub fn ntp(allium_base: &Path) -> Option<bool> {
    let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(crate::net::settings_file(allium_base)).ok()?).ok()?;
    Some(v.get("ntp").and_then(|w| w.as_bool()).unwrap_or(false))
}

/// Switches the clock over Wi-Fi as Allium's own switch does (see the module). Err: why nothing was switched.
pub fn set_ntp(allium_base: &Path, on: bool, runner: &dyn crate::net::Runner) -> Result<(), String> {
    let _lock = crate::net::radio_lock(allium_base)?;
    let file = crate::net::settings_file(allium_base);
    let text = std::fs::read_to_string(&file).map_err(|_| "set up Wi-Fi in Allium first".to_string())?;
    let mut v: serde_json::Value = serde_json::from_str(&text).map_err(|_| "Allium's wifi.json is not readable".to_string())?;
    v.as_object_mut().ok_or_else(|| "Allium's wifi.json is not readable".to_string())?.insert("ntp".into(), serde_json::Value::Bool(on));
    let bytes = serde_json::to_vec(&v).map_err(|e| e.to_string())?;
    crate::wifi_ui::write_wpa_atomic(&file, &bytes).map_err(|e| e.to_string())?;
    if on {
        runner.run(vec![allium_base.join("scripts/ntp-sync.sh")]);
    }
    Ok(())
}

/// Allium's power settings file.
fn power_file(allium_base: &Path) -> PathBuf {
    allium_base.join("state/power.json")
}

/// Allium's sleep timer in minutes (0: never); Allium's own default, 5, without a power.json.
pub fn sleep_minutes(allium_base: &Path) -> i32 {
    std::fs::read_to_string(power_file(allium_base))
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .and_then(|v| v.get("auto_sleep_duration_minutes")?.as_i64())
        .map_or(5, |m| m as i32)
}

/// Sets Allium's sleep timer: the one field of power.json, the rest as it is; without a readable file, Allium's own
/// defaults with it (alliumd drops a file it cannot read whole, so it is always written whole).
pub fn set_sleep(allium_base: &Path, minutes: i32) -> Result<(), String> {
    let file = power_file(allium_base);
    let mut v = std::fs::read_to_string(&file)
        .ok()
        .and_then(|t| serde_json::from_str::<serde_json::Value>(&t).ok())
        .filter(|v| ["power_button_action", "lid_close_action", "auto_sleep_when_charging"].iter().all(|k| v.get(k).is_some()))
        .unwrap_or_else(|| {
            serde_json::json!({
                "power_button_action": "Suspend",
                "lid_close_action": "Shutdown",
                "auto_sleep_when_charging": true,
                "auto_sleep_duration_minutes": 5,
                "volume_on_startup": "Restore"
            })
        });
    v.as_object_mut().ok_or("power.json")?.insert("auto_sleep_duration_minutes".into(), serde_json::Value::from(minutes.max(0)));
    if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    }
    pocket_ui::fsutil::write_atomic(&file, &serde_json::to_vec(&v).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
}

/// Free and total bytes on the file system of `path`: `Some((free, total))`.
pub fn storage_bytes(path: &Path) -> Option<(u64, u64)> {
    let c = std::ffi::CString::new(path.as_os_str().as_encoded_bytes()).ok()?;
    // SAFETY: statvfs fills the struct we hand it.
    let mut st: libc::statvfs = unsafe { std::mem::zeroed() };
    if unsafe { libc::statvfs(c.as_ptr(), &mut st) } != 0 {
        return None;
    }
    let fr = st.f_frsize as u64;
    Some((st.f_bavail as u64 * fr, st.f_blocks as u64 * fr))
}

/// Free bytes on the file system of `path`.
pub fn free_bytes(path: &Path) -> Option<u64> {
    storage_bytes(path).map(|(free, _)| free)
}

/// The memory pocket-ui mini holds now (VmRSS), in bytes.
pub fn memory_now() -> Option<u64> {
    let s = std::fs::read_to_string("/proc/self/status").ok()?;
    let kb: u64 = s.lines().find(|l| l.starts_with("VmRSS:"))?.split_whitespace().nth(1)?.parse().ok()?;
    Some(kb * 1024)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mini-system-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(d.join("state")).unwrap();
        d
    }

    #[test]
    fn brightness_goes_in_tens_as_allium_counts_it_and_never_dark() {
        assert_eq!((level_of(0), level_of(45), level_of(50), level_of(100), level_of(3)), (1, 5, 5, 10, 1));
        assert_eq!((duty_of(1), duty_of(7), duty_of(10), duty_of(0)), (10, 70, 100, 10));
        let d = temp("pwm");
        let f = d.join("duty_cycle");
        std::fs::write(&f, "60\n").unwrap();
        assert_eq!(level(&f), Some(6));
        set_level(&f, 9).unwrap();
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "90");
        assert_eq!(level(&d.join("none")), None, "no backlight file: no level, nothing written");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_chosen_brightness_comes_back_once_after_power_on_unless_allium_changed_it() {
        let d = temp("again");
        let (f, m) = (d.join("duty_cycle"), d.join("marker"));
        std::fs::write(&f, "50").unwrap();
        std::fs::write(d.join("state/alliumd.json"), r#"{"time":"2026-01-01T00:00:00Z","volume":10,"brightness":50}"#).unwrap();
        // Power on: alliumd set its own 50; ours was 8, chosen while alliumd's file said 50.
        assert_eq!(after_power_on(Some((8, Some(50))), &d, &f, &m), (Some(8), true));
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "80");
        // Back from a game: not again (the player may have used MENU + Up meanwhile).
        std::fs::write(&f, "35").unwrap();
        assert_eq!(after_power_on(Some((8, Some(50))), &d, &f, &m), (None, true));
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "35");
        // The next power on, after MENU + Down in a game: alliumd saved 35; Allium's choice is the newer one.
        std::fs::remove_file(&m).unwrap();
        std::fs::write(d.join("state/alliumd.json"), r#"{"time":"2026-01-01T00:00:00Z","volume":10,"brightness":35}"#).unwrap();
        assert_eq!(after_power_on(Some((8, Some(50))), &d, &f, &m), (None, false));
        assert_eq!(std::fs::read_to_string(&f).unwrap(), "35");
        std::fs::remove_dir_all(&d).unwrap();
    }

    struct Ran(std::cell::RefCell<Vec<Vec<PathBuf>>>);
    impl crate::net::Runner for Ran {
        fn run(&self, scripts: Vec<PathBuf>) {
            self.0.borrow_mut().push(scripts);
        }
    }

    #[test]
    fn the_clock_switch_is_allium_s_ntp_field_and_its_script() {
        let d = temp("ntp");
        let ran = Ran(Default::default());
        assert_eq!(ntp(&d), None);
        assert!(set_ntp(&d, true, &ran).is_err(), "no wifi.json: Wi-Fi was never set up in Allium");
        assert!(ran.0.borrow().is_empty());
        std::fs::write(d.join("state/wifi.json"), r#"{"wifi":true,"ssid":"home","password":"x","ntp":false,"telnet":false,"ftp":false}"#).unwrap();
        assert_eq!(ntp(&d), Some(false));
        set_ntp(&d, true, &ran).unwrap();
        assert_eq!(ntp(&d), Some(true));
        assert_eq!(ran.0.borrow().as_slice(), &[vec![d.join("scripts/ntp-sync.sh")]]);
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(d.join("state/wifi.json")).unwrap()).unwrap();
        assert_eq!((v["ssid"].as_str(), v["password"].as_str(), v["wifi"].as_bool()), (Some("home"), Some("x"), Some(true)), "the rest stays");
        set_ntp(&d, false, &ran).unwrap();
        assert_eq!(ran.0.borrow().len(), 1, "off runs nothing");
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn sleep_is_allium_s_power_json_written_whole() {
        let d = temp("sleep");
        assert_eq!(sleep_minutes(&d), 5, "Allium's default without a file");
        set_sleep(&d, 10).unwrap();
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(d.join("state/power.json")).unwrap()).unwrap();
        assert_eq!(v["auto_sleep_duration_minutes"], 10);
        assert_eq!(v["lid_close_action"], "Shutdown", "a whole file alliumd can read");
        std::fs::write(d.join("state/power.json"), r#"{"power_button_action":"Shutdown","lid_close_action":"Nothing","auto_sleep_when_charging":false,"auto_sleep_duration_minutes":20,"volume_on_startup":"Muted"}"#).unwrap();
        assert_eq!(sleep_minutes(&d), 20);
        set_sleep(&d, 0).unwrap();
        let v: serde_json::Value = serde_json::from_str(&std::fs::read_to_string(d.join("state/power.json")).unwrap()).unwrap();
        assert_eq!((v["auto_sleep_duration_minutes"].as_i64(), v["power_button_action"].as_str(), v["volume_on_startup"].as_str()), (Some(0), Some("Shutdown"), Some("Muted")));
        assert_eq!(crate::settings::next_sleep(20, 1), 30);
        assert_eq!(crate::settings::next_sleep(20, -1), 10);
        assert_eq!(crate::settings::next_sleep(30, 1), 0);
        assert_eq!(crate::settings::next_sleep(0, -1), 30);
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn about_knows_the_free_space_and_the_memory() {
        assert!(free_bytes(&std::env::temp_dir()).is_some_and(|b| b > 0));
        assert!(memory_now().is_some_and(|b| b > 1 << 20));
    }
}
