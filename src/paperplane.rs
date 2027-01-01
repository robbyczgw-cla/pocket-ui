//! Native frontend on the read-only PaperPlane system.
#[cfg(unix)]
pub mod services;

pub fn host() -> bool {
    std::env::var("POCKETUI_HOST").is_ok_and(|h| h.trim() == "paperplane")
}

/// The start script gives pocket-ui a second malloc arena for the threads that paint the shelf. Everything pocket-ui
/// starts (a player, PICO-8, a tool) inherits its environment and gets one arena again, as the rest of the session has.
/// pocket-ui keeps its two: glibc took the number when the process began. Call it before the first thread.
///
/// Only a number that is there is replaced. A new variable would move glibc's table of the environment to the heap, and
/// the next one (`TZ`, during the start) would free that table under a thread that is starting a program with it.
pub fn one_arena_for_children() {
    const ARENAS: &str = "MALLOC_ARENA_MAX";
    if host() && std::env::var_os(ARENAS).is_some() {
        std::env::set_var(ARENAS, "1");
    }
}

/// Without Wi-Fi nothing sets the clock at a start: it goes on from the time that was set by hand (`rtc::kept_time`).
#[cfg(target_os = "linux")]
pub fn keep_the_clock() {
    if !host() || crate::proc::mock() {
        return;
    }
    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |t| t.as_secs() as i64);
    if let Some(kept) = crate::rtc::kept_time(std::path::Path::new(crate::rtc::SYSFS), now, crate::clock_check::built_unix()) {
        println!("time: the clock goes on from the hardware clock: {:?}", crate::manual_time::set_system_clock(kept));
    }
}

pub fn hides(key: &str) -> bool {
    host() && (matches!(key,
        "updates" | "hdmi" | "hdmi_audio" | "file_sharing" | "smb"
        | "bluetooth_audio" | "bt_audio" | "leds")
        || matches!(key, "time" | "timezone") && !zones_available()
        || matches!(key, "remote" | "ssh") && !remote_available()
        || service_missing(key)
        || crate::baseos::no_motor(key, crate::rumble::motor_found()))
}

/// Syncthing and Tailscale are the system's own: no row where the image lacks one or has no Wi-Fi. Looked at once, as the
/// image doesn't change while it runs.
#[cfg(unix)]
fn service_missing(key: &str) -> bool {
    use services::{Place, SYNCTHING, TAILSCALE};
    static THERE: std::sync::OnceLock<[bool; 2]> = std::sync::OnceLock::new();
    let there = |i: usize| THERE.get_or_init(|| [&SYNCTHING, &TAILSCALE].map(|s| Place::here().available(s)))[i];
    match key {
        "sync" | "syncthing" => !there(0),
        "tailscale" => !there(1),
        _ => false,
    }
}
#[cfg(not(unix))]
fn service_missing(key: &str) -> bool {
    matches!(key, "sync" | "syncthing" | "tailscale")
}

/// The system has no zone data: the start script links what the package brings.
fn zones_available() -> bool {
    crate::system_ctl::RealHw::system().has_time()
}

/// Remote access needs Wi-Fi and the package's own server (`brick-ssh`): the system's would take the system's password.
fn remote_available() -> bool {
    static THERE: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *THERE.get_or_init(|| {
        let conf = std::env::var_os("PPWIFI_DEVICE_CONF").filter(|p| !p.is_empty());
        let server = std::env::var_os("BRICK_HW").map(|hw| std::path::Path::new(&hw).with_file_name("dropbearmulti"));
        std::path::Path::new(conf.as_deref().unwrap_or("/etc/ppwifi/device.conf".as_ref())).is_file() && server.is_some_and(|p| p.is_file())
    })
}

/// Whether this image has Bluetooth. The start script links the Bluetooth helpers on every handheld, so only the file
/// the system's own service reads tells (`PPBT_DEVICE_CONF`, as `ppbt` names it).
pub fn has_bluetooth_image() -> bool {
    let conf = std::env::var_os("PPBT_DEVICE_CONF").filter(|p| !p.is_empty());
    std::path::Path::new(conf.as_deref().unwrap_or("/etc/ppbt/device.conf".as_ref())).is_file()
}

#[cfg(all(test, target_os = "linux"))]
#[path = "../tests/common/hosts.rs"]
mod hosts;
#[cfg(all(test, target_os = "linux"))]
pub(crate) use hosts::{check_hosts, check_hosts_with, check_hosts_with_cores};

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use crate::{audio_route, brick_profile, device, update, update_hint};

    #[test]
    fn card_services() {
        check_hosts(|h| {
            let card = matches!(h, "paperplane" | "baseos");
            assert_eq!(brick_profile::card_bluetooth(), card || h == "brick-card");
            assert_eq!(brick_profile::sharing_missing(), card || h == "brick-card");
            assert_eq!(brick_profile::picture_rows_out(), h != "linux");
        });
    }

    #[test]
    fn sound() {
        check_hosts(|h| {
            assert_eq!(audio_route::native_alsa_host(), h != "linux");
            assert_eq!(audio_route::route_file_host(), matches!(h, "baseos" | "brick-card"));
            assert_eq!(audio_route::exclusive_pcm_host(), h == "baseos");
        });
    }

    #[test]
    fn settings() {
        check_hosts(|h| {
            for k in ["updates", "remote", "tailscale", "sync", "time", "leds", "file_sharing",
                      "hdmi", "bluetooth_audio", "timezone"] {
                assert_eq!(hides(k), h == "paperplane", "{k}");
                if h == "paperplane" { assert!(device::hides(k, true, false), "{k}"); }
            }
            assert_eq!(device::hides("updates", true, false), h == "paperplane");
            // The TV profile follows the screen that pocket-fb reports. The start script picks the screen, so there are no HDMI rows.
            let card = matches!(h, "paperplane" | "baseos");
            assert_eq!(device::launcher_switches_tv(), card);
            assert_eq!(device::hides("dock_mode", true, false), !card);
            assert_eq!(hides("hdmi_audio"), h == "paperplane");
            assert!(!hides("bluetooth") && !hides("radios"));
        });
    }

    /// Remote access shows only on an image with Wi-Fi and pocket-ui's own SSH server.
    #[test]
    fn remote_access_needs_wifi_and_our_server() {
        let image = tempfile::tempdir().unwrap();
        let (conf, bin) = (image.path().join("device.conf"), image.path().join("bin"));
        std::fs::create_dir(&bin).unwrap();
        for (wifi, server) in [(true, true), (true, false), (false, true)] {
            for (file, there) in [(&conf, wifi), (&bin.join("dropbearmulti"), server)] {
                if there { std::fs::write(file, "").unwrap() } else { let _ = std::fs::remove_file(file); }
            }
            check_hosts_with(|cmd, _| { cmd.env("PPWIFI_DEVICE_CONF", &conf).env("BRICK_HW", bin.join("brick-hw")).env("REMOTE_THERE", (wifi && server).to_string()); }, |h| {
                let there = std::env::var("REMOTE_THERE").unwrap() == "true";
                for k in ["remote", "ssh"] {
                    assert_eq!(hides(k), h == "paperplane" && !there, "{k} on {h}");
                }
            });
        }
    }

    /// The Haptics rows go where the look at the start found nothing to vibrate, and stay until it has looked.
    #[test]
    fn haptics_need_a_motor() {
        use crate::rumble;
        check_hosts_with(|cmd, _| { cmd.env("POCKET_RUMBLE_DEVICE", "/nonexistent/motor"); }, |h| {
            let hidden = || ["haptics", "game_rumble"].map(|k| device::hides(k, true, false));
            assert_eq!(hidden(), [false; 2], "not looked yet");
            let decides = rumble::motor_decides();
            if decides { rumble::look_for_motor(); }
            let limit = std::time::Instant::now() + std::time::Duration::from_secs(5);
            while decides && rumble::motor_found().is_none() {
                assert!(std::time::Instant::now() < limit, "the look for a motor never ended");
                std::thread::sleep(std::time::Duration::from_millis(1));
            }
            assert_eq!(hidden(), [matches!(h, "paperplane" | "baseos" | "darkos"); 2]);
        });
    }

    #[test]
    fn channel() {
        check_hosts(|h| {
            let expected = match h {
                "paperplane" => "",
                "baseos" => update::BASEOS_DEFAULT_URL,
                "darkos" => update::DARKOS_DEFAULT_URL,
                "brick-card" => update::BRICK_DEFAULT_URL,
                _ => update::DEFAULT_URL,
            };
            assert_eq!(update::default_url(), expected);
            assert_eq!(update_hint::current_expected_public_channel(), expected);
        });
    }

    #[test]
    fn updates_refused_even_with_a_custom_url() {
        check_hosts(|h| {
            if h == "paperplane" {
                let rel = update::Release {
                    version: "1".into(), url: "app".into(), mirrors: vec![], preferred_sources: vec![],
                    sha256: String::new(), size: 0, notes: String::new(),
                };
                let url = "file:///nonexistent/update.json";
                assert_eq!(update::fetch_manifest(url).unwrap_err(), update::DISABLED);
                assert_eq!(update::install(&rel, url, &update::Cancel::new(), &|_| panic!()).unwrap_err(), update::DISABLED);
            } else {
                assert!(!update::default_url().is_empty());
            }
        });
    }
}
