//! Native frontend on the read-only PaperPlane system.
pub fn host() -> bool {
    std::env::var("POCKETUI_HOST").is_ok_and(|h| h.trim() == "paperplane")
}

pub fn hides(key: &str) -> bool {
    host() && (matches!(key,
        "updates" | "hdmi" | "hdmi_audio" | "file_sharing" | "smb" | "remote" | "ssh"
        | "tailscale" | "sync" | "syncthing" | "bluetooth_audio" | "bt_audio" | "leds"
        | "time" | "timezone")
        || crate::baseos::no_motor(key, crate::rumble::motor_found()))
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
