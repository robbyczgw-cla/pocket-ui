//! pocket-ui OS leaves three things off that ROCKNIX starts by itself at every boot (decided 30.11.2026):
//! - `rocknix-report-stats` (timer and service): five minutes after boot it posts the last 12 characters of the
//!   machine id, the ROCKNIX version and build, the chip family and the device's model to `https://stats.rocknix.org`
//!   (/usr/bin/rocknix-report-stats). ROCKNIX has no setting for it (no system.cfg key, no menu entry).
//! - `rpcbind` (socket and service): listens on TCP and UDP 111 on every interface; only NFSv3 mounts need it.
//! - `wsdd2`: Windows network discovery. Its unit says `BindsTo=smbd.service`, so its boot start starts Samba's smbd
//!   with file sharing off. ROCKNIX's own Samba switch (`samba.enabled`, autostart's 002-samba) starts nmbd and smbd
//!   and never wsdd2; pocket-ui's file sharing (`wifi`) starts and stops nmbd and smbd itself, and the manual connects by
//!   the device's name or address, so sharing works the same without it. SSH and Samba themselves are not touched.
//!
//! Every ROCKNIX family we ship (H700, RK3326, RK3566, SM4450, SM8250, SM8550; 20261001 and 20261101) has these units
//! under the same names in /usr/lib/systemd/system, wanted by timers.target / multi-user.target links in the read-only
//! SYSTEM image. They are masked the way `systemctl mask` does it: a link to /dev/null under the unit's name in the
//! unit folder for local units, which ROCKNIX moved to /storage/.config/system.d (its systemd patch "move
//! /etc/systemd/system to /storage/.config/system.d"), so it survives reboots and ROCKNIX updates.
//!
//! Two ways in: the SD image puts the links into its first-start files (scripts/image/build.sh, checked by
//! scripts/image/check.sh); cards made before that get them from pocket-ui itself, once after its first frame
//! ([`ensure`], src/main.rs), because an app update replaces only the programs, not the launcher or the image's files.
//! Only on pocket-ui OS (`update::OS_BRAND_FILE`): a ROCKNIX card with pocket-ui added keeps ROCKNIX's choices.
//! A unit the system doesn't have is skipped, and a file of the owner's under one of these names is left alone (a
//! link to /dev/null is what `systemctl mask` leaves too). Nothing is written or run when all is in place.

use std::path::Path;
use std::process::{Command, Stdio};
use std::time::Duration;

/// The units masked on pocket-ui OS, timers and sockets before the services they start (the order they are stopped in).
pub const UNITS: [&str; 5] = [
    "rocknix-report-stats.timer",
    "rocknix-report-stats.service",
    "rpcbind.socket",
    "rpcbind.service",
    "wsdd2.service",
];

/// Where ROCKNIX's units are (read-only SYSTEM image).
pub const SYSTEM_UNITS: &str = "/usr/lib/systemd/system";
/// systemd's folder for local units on ROCKNIX (its /etc/systemd/system), where `systemctl mask` writes.
pub const LOCAL_UNITS: &str = "/storage/.config/system.d";

/// Links every unit of [`UNITS`] that `system` has and `local` has no file for to /dev/null in `local`. Returns the
/// units it masked now, in [`UNITS`]' order.
pub fn mask_in(system: &Path, local: &Path) -> Result<Vec<&'static str>, String> {
    let todo: Vec<&'static str> = UNITS
        .into_iter()
        .filter(|u| system.join(u).symlink_metadata().is_ok() && local.join(u).symlink_metadata().is_err())
        .collect();
    if todo.is_empty() {
        return Ok(todo);
    }
    std::fs::create_dir_all(local).map_err(|e| format!("couldn't make {}: {e}", local.display()))?;
    let mut done = Vec::new();
    for unit in todo {
        match std::os::unix::fs::symlink("/dev/null", local.join(unit)) {
            Ok(()) => done.push(unit),
            // Made by someone else since we looked: theirs.
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("couldn't mask {unit}: {e} (masked before it: {done:?})")),
        }
    }
    Ok(done)
}

/// [`mask_in`] on pocket-ui OS (`brand` is there), then systemd reads its units again and the units masked now stop:
/// the ports close at once, and the stats are not sent in this boot unless the timer already fired (5 minutes after
/// boot). An smbd that wsdd2 already started keeps running until sharing is switched off or the next boot. `pending`
/// names the units masked but not yet stopped (written before the links, removed once they stopped): a reload or stop
/// that failed, or a pocket-ui ended in between, is done at the next start. `systemctl` runs one command and says
/// whether it worked. Returns the units stopped now; empty off pocket-ui OS and when everything was in place.
pub fn ensure_at(
    brand: &Path,
    system: &Path,
    local: &Path,
    pending: &Path,
    mut systemctl: impl FnMut(&[&str]) -> bool,
) -> Result<Vec<&'static str>, String> {
    if !brand.is_file() {
        return Ok(Vec::new());
    }
    let left = std::fs::read_to_string(pending).unwrap_or_default();
    let todo = |u: &&str| system.join(u).symlink_metadata().is_ok() && local.join(u).symlink_metadata().is_err();
    let stop: Vec<&'static str> = UNITS.into_iter().filter(|u| todo(u) || left.lines().any(|l| l == *u)).collect();
    if stop.is_empty() {
        return Ok(stop);
    }
    if let Some(dir) = pending.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    // Written beside it and renamed (`fsutil::write_atomic`): a kill in the middle keeps the earlier list.
    crate::fsutil::write_atomic(pending, (stop.join("\n") + "\n").as_bytes()).map_err(|e| format!("couldn't write {}: {e}", pending.display()))?;
    mask_in(system, local)?;
    if !systemctl(&["daemon-reload"]) {
        return Err(format!("masked {stop:?}, but `systemctl daemon-reload` failed: tried again at the next start"));
    }
    let mut args = vec!["stop"];
    args.extend(stop.iter().copied());
    if !systemctl(&args) {
        return Err(format!("masked {stop:?}, but stopping them failed: tried again at the next start"));
    }
    let _ = std::fs::remove_file(pending);
    Ok(stop)
}

/// The units masked but not yet stopped ([`ensure_at`]), in pocket-ui's data folder.
pub const PENDING: &str = "/storage/.config/pocket-ui/rocknix-quiet-pending";

/// [`ensure_at`] for this device. Run after the first frame, on its own thread.
pub fn ensure() -> Result<Vec<&'static str>, String> {
    let paths = (crate::update::OS_BRAND_FILE, SYSTEM_UNITS, LOCAL_UNITS, PENDING);
    ensure_at(Path::new(paths.0), Path::new(paths.1), Path::new(paths.2), Path::new(paths.3), |args| {
        let mut cmd = Command::new("systemctl");
        cmd.args(args).stdin(Stdio::null()).stdout(Stdio::null());
        crate::proc::status_with_timeout(&mut cmd, Duration::from_secs(20)).is_ok_and(|s| s.success())
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;
    use std::path::PathBuf;

    /// A ROCKNIX 20261101 card: the units in the system folder, an empty local folder, and our image's brand file.
    fn card(units: &[&str]) -> (TestDir, PathBuf, PathBuf, PathBuf, PathBuf) {
        let t = TestDir::new("rocknix-quiet");
        let system = t.join("usr/lib/systemd/system");
        let local = t.join("storage/.config/system.d");
        std::fs::create_dir_all(&system).unwrap();
        std::fs::create_dir_all(local.join("essway.service.d")).unwrap();
        for u in units {
            std::fs::write(system.join(u), "[Unit]\n").unwrap();
        }
        let brand = t.join("flash/pocket-ui-info/pocket-ui-os.txt");
        std::fs::create_dir_all(brand.parent().unwrap()).unwrap();
        std::fs::write(&brand, "NAME=\"pocket-ui OS\"\nVERSION=0.8.1\n").unwrap();
        let pending = t.join("storage/.config/pocket-ui/rocknix-quiet-pending");
        (t, brand, system, local, pending)
    }

    fn masked(local: &Path, unit: &str) -> bool {
        std::fs::read_link(local.join(unit)).is_ok_and(|l| l == Path::new("/dev/null"))
    }

    #[test]
    fn on_pocket_ui_os_the_stats_rpcbind_and_wsdd2_are_masked_and_stopped_once() {
        let (_t, brand, system, local, pending) = card(&UNITS);
        let mut calls: Vec<String> = Vec::new();
        let got = ensure_at(&brand, &system, &local, &pending, |a| {
            calls.push(a.join(" "));
            true
        })
        .unwrap();
        assert_eq!(got, UNITS.to_vec());
        for u in UNITS {
            assert!(masked(&local, u), "{u} is linked to /dev/null in the local unit folder");
        }
        assert_eq!(calls, vec!["daemon-reload".to_string(), format!("stop {}", UNITS.join(" "))]);
        // The next start finds everything in place: nothing written, nothing run, nothing to log.
        calls.clear();
        assert!(ensure_at(&brand, &system, &local, &pending, |a| {
            calls.push(a.join(" "));
            true
        })
        .unwrap()
        .is_empty());
        assert!(calls.is_empty(), "a second start runs no systemctl: {calls:?}");
        assert!(!pending.exists(), "nothing pending after a clean run");
    }

    #[test]
    fn a_rocknix_card_with_pocket_ui_added_keeps_rocknix_choices() {
        let (_t, brand, system, local, pending) = card(&UNITS);
        std::fs::remove_file(&brand).unwrap();
        let mut calls = 0;
        assert!(ensure_at(&brand, &system, &local, &pending, |_| {
            calls += 1;
            true
        })
        .unwrap()
        .is_empty());
        assert_eq!(calls, 0);
        for u in UNITS {
            assert!(local.join(u).symlink_metadata().is_err(), "{u} untouched without pocket-ui OS");
        }
    }

    #[test]
    fn a_unit_the_system_lacks_is_skipped_and_a_file_of_the_owner_stays() {
        // A ROCKNIX without wsdd2, and an owner who put their own rpcbind.socket in place.
        let (_t, brand, system, local, pending) = card(&UNITS[..4]);
        std::fs::write(local.join("rpcbind.socket"), "[Socket]\nListenStream=/run/rpcbind.sock\n").unwrap();
        let mut stopped = String::new();
        let got = ensure_at(&brand, &system, &local, &pending, |a| {
            if a[0] == "stop" {
                stopped = a.join(" ");
            }
            true
        })
        .unwrap();
        assert_eq!(got, vec!["rocknix-report-stats.timer", "rocknix-report-stats.service", "rpcbind.service"]);
        assert_eq!(std::fs::read_to_string(local.join("rpcbind.socket")).unwrap(), "[Socket]\nListenStream=/run/rpcbind.sock\n");
        assert!(local.join("wsdd2.service").symlink_metadata().is_err(), "no mask for a unit the system doesn't have");
        assert_eq!(stopped, "stop rocknix-report-stats.timer rocknix-report-stats.service rpcbind.service");
    }

    #[test]
    fn a_failed_reload_is_reported_and_the_masks_stay_for_the_next_boot() {
        let (_t, brand, system, local, pending) = card(&UNITS);
        let err = ensure_at(&brand, &system, &local, &pending, |a| a[0] != "daemon-reload").unwrap_err();
        assert!(err.contains("daemon-reload"), "{err}");
        assert!(UNITS.iter().all(|u| masked(&local, u)));
        // The next start (same boot) finds the links and still reloads and stops them, once.
        let mut calls: Vec<String> = Vec::new();
        let got = ensure_at(&brand, &system, &local, &pending, |a| {
            calls.push(a.join(" "));
            true
        })
        .unwrap();
        assert_eq!(got, UNITS.to_vec());
        assert_eq!(calls, vec!["daemon-reload".to_string(), format!("stop {}", UNITS.join(" "))]);
        assert!(!pending.exists(), "done: nothing pending");
        assert!(ensure_at(&brand, &system, &local, &pending, |_| panic!("nothing left to run")).unwrap().is_empty());
    }

    #[test]
    fn a_pocket_ui_ended_between_the_links_and_the_stop_stops_them_at_its_next_start() {
        let (_t, brand, system, local, pending) = card(&UNITS);
        // As a kill right after mask_in leaves it: the pending list and the links, no reload, no stop.
        std::fs::create_dir_all(pending.parent().unwrap()).unwrap();
        std::fs::write(&pending, "rpcbind.socket\nrpcbind.service\n").unwrap();
        for u in ["rpcbind.socket", "rpcbind.service"] {
            std::os::unix::fs::symlink("/dev/null", local.join(u)).unwrap();
        }
        let mut stopped = String::new();
        let got = ensure_at(&brand, &system, &local, &pending, |a| {
            if a[0] == "stop" {
                stopped = a.join(" ");
            }
            true
        })
        .unwrap();
        assert_eq!(got, UNITS.to_vec(), "the ones left over and the ones not masked yet");
        assert_eq!(stopped, format!("stop {}", UNITS.join(" ")));
        assert!(!pending.exists());
    }

    #[test]
    fn ssh_and_samba_are_never_masked_or_stopped() {
        for u in UNITS {
            for kept in ["sshd", "smbd", "nmbd", "samba", "essway", "tailscale", "connman", "iwd"] {
                assert!(!u.starts_with(kept), "{u} must stay");
            }
        }
    }

    /// The SD image puts the same links into its first-start files, and its check expects exactly those.
    #[test]
    fn the_sd_image_seeds_the_same_masks_and_its_check_expects_them() {
        let root = crate::testutil::manifest_dir();
        let build = std::fs::read_to_string(root.join("scripts/image/build.sh")).unwrap();
        let check = std::fs::read_to_string(root.join("scripts/image/check.sh")).unwrap();
        assert!(build.contains(&format!("QUIET_UNITS=\"{}\"", UNITS.join(" "))), "scripts/image/build.sh QUIET_UNITS");
        for u in UNITS {
            assert!(
                check.contains(&format!("777 0:0 l ./.pocket-seed/.config/system.d/{u} /dev/null")),
                "scripts/image/check.sh expects the {u} mask in .pocket-seed"
            );
        }
    }
}
