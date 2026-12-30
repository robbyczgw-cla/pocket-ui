//! Remote access over SSH, switched in Settings (docs/SECURITY-HARDENING.md).
//! Off unless the user turns it on; then root can log in with this
//! device's password (shown on screen, same kind as the file sharing password) or a key from
//! /storage/.ssh/authorized_keys. It stays on until switched off, and is off after a restart. A developer device keeps SSH on for good with the `dev-ssh` marker file: pocket-ui starts sshd there
//! whenever it finds it off (at start and on the page), and shows the real state.

/// PaperPlaneOS opens its SSH for one session at a time, with a password of its own.
#[cfg(all(target_os = "linux", feature = "brick"))]
pub mod paperplane;

pub const SSH_PORT: u16 = 22;
/// Present on development devices: SSH stays on, the switch leaves it alone.
pub const DEV_MARKER: &str = "/storage/.config/pocket-ui/dev-ssh";
pub const PASSWORD_PATH: &str = "/storage/.config/pocket-ui/remote/password";
/// Exists while SSH runs because of our switch; on /run, so it is gone after a restart.
pub const OWNED_MARKER: &str = "/run/pocket-ui-ssh-on";
/// ROCKNIX's sshd.service only starts while this file exists (ConditionPathExists).
pub const SERVICE_FLAG: &str = "/storage/.cache/services/sshd.conf";

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Mode {
    Off,
    /// Turned on with our switch.
    On,
    /// `dev-ssh` marker and sshd runs: always on, the switch leaves it alone.
    Dev,
    /// `dev-ssh` marker but sshd is not running (ROCKNIX's `sshd.conf` gone, e.g. `ssh.enabled` reset after a hard
    /// power-off): pocket-ui starts it ([`keep_dev_ssh`]); never shown as on.
    DevDown,
    /// sshd runs, but not because of our switch (ROCKNIX's `ssh.enabled`, the kernel command line).
    External,
}

impl Mode {
    /// Whether sshd runs: what the page and the Settings row may call on.
    pub fn running(self) -> bool {
        matches!(self, Mode::On | Mode::Dev | Mode::External)
    }
}

/// A developer device whose sshd is not running: pocket-ui starts it (at start and when the page looks).
pub fn needs_start(mode: Mode) -> bool {
    mode == Mode::DevDown
}

/// The card runs its own SSH and Tailscale helpers (the Brick card's `brick-ssh`, `brick-tailscale` behind `systemctl`): the
/// TrimUI Brick's own card (`brick_standalone`) and BaseOS, whose card carries the same helpers. Shared with
/// `tailscale::brick_card`.
#[cfg(feature = "brick")]
pub fn own_card_in(brick_standalone: bool, baseos: bool) -> bool {
    brick_standalone || baseos
}

/// [`own_card_in`] for this device.
#[cfg(feature = "brick")]
pub fn own_card() -> bool {
    own_card_in(crate::device::brick() && crate::brick_profile::standalone(), crate::baseos::host())
}

/// ROCKNIX, dArkOS and the desktop: SSH is the system's own.
#[cfg(not(feature = "brick"))]
pub fn own_card() -> bool {
    false
}

/// Whether the running SSH takes the password stored in [`PASSWORD_PATH`]. Our switch sets it. On a card with its own helpers
/// ([`own_card`]) `brick-ssh` starts dropbear with that very file on a developer device too. Everywhere else root's password
/// is the system's: the stored one may be from an earlier switch and is not the one that works.
pub fn takes_our_password(mode: Mode, own_card: bool) -> bool {
    mode == Mode::On || (mode == Mode::Dev && own_card)
}

pub fn mode(running: bool, owned: bool, dev: bool) -> Mode {
    match (dev, running, owned) {
        (true, true, _) => Mode::Dev,
        (true, false, _) => Mode::DevDown,
        (false, true, true) => Mode::On,
        (false, true, false) => Mode::External,
        (false, false, _) => Mode::Off,
    }
}

#[cfg(target_os = "linux")]
mod imp {
    use super::*;
    use std::path::Path;
    use std::process::Command;

    fn sh(script: &str, args: &[&str]) -> Result<(), String> {
        let out = Command::new("sh").arg("-c").arg(script).arg("_").args(args).output().map_err(|e| e.to_string())?;
        if out.status.success() {
            Ok(())
        } else {
            Err(String::from_utf8_lossy(&out.stderr).lines().last().unwrap_or("failed").trim().to_string())
        }
    }

    /// The TrimUI Brick's own card (docs/TRIMUI-BRICK-REMOTE.md): no ROCKNIX and no systemd. `systemctl start|stop sshd` is the card's
    /// stand-in (brick-ssh): dropbear takes this device's password from `PASSWORD_PATH` itself, so root's password in the firmware is
    /// never changed, and a key from the card's `authorized_keys` works too. The marker is in the card's RAM folder (there is no /run).
    #[cfg(feature = "brick")]
    fn brick_card() -> bool {
        super::own_card()
    }

    #[cfg(feature = "brick")]
    fn owned_marker() -> std::path::PathBuf {
        match std::env::var_os("XDG_RUNTIME_DIR").filter(|_| brick_card()) {
            Some(run) => Path::new(&run).join("pocket-ui-ssh-on"),
            None => OWNED_MARKER.into(),
        }
    }

    #[cfg(not(feature = "brick"))]
    pub fn current() -> Mode {
        let running = Command::new("systemctl").args(["is-active", "--quiet", "sshd"]).status().is_ok_and(|s| s.success());
        mode(running, Path::new(OWNED_MARKER).exists(), Path::new(DEV_MARKER).exists())
    }

    #[cfg(feature = "brick")]
    pub fn current() -> Mode {
        if crate::paperplane::host() {
            return if paperplane::look().state == paperplane::State::On { Mode::On } else { Mode::Off };
        }
        let running = Command::new("systemctl").args(["is-active", "--quiet", "sshd"]).status().is_ok_and(|s| s.success());
        mode(running, owned_marker().exists(), Path::new(DEV_MARKER).exists())
    }

    /// A developer device (`dev-ssh`) whose sshd is not running: starts it. ROCKNIX's sshd.service only starts with
    /// `SERVICE_FLAG`, which its boot script removes when `ssh.enabled` is not 1, so the flag is made again first; the
    /// Brick's card has its own stand-in for `systemctl`. `None`: nothing to do (no marker, or sshd runs).
    pub fn keep_dev_ssh() -> Option<Result<(), String>> {
        // Only a press on the device opens SSH there.
        #[cfg(feature = "brick")]
        if crate::paperplane::host() {
            return None;
        }
        if !needs_start(current()) {
            return None;
        }
        #[cfg(feature = "brick")]
        if brick_card() {
            return Some(sh("systemctl start sshd", &[]).map_err(|e| format!("SSH did not start: {e}")));
        }
        let started = sh("mkdir -p /storage/.cache/services && touch \"$1\" && systemctl start sshd", &[SERVICE_FLAG]);
        Some(started.map_err(|e| format!("SSH did not start: {e}")))
    }

    /// Sets this device's password (created once) as root's, then starts sshd for this session.
    /// ROCKNIX's `ssh.enabled` stays 0, so SSH is off again after a restart.
    pub fn turn_on() -> Result<String, String> {
        // It takes the page that shows what it means, and its password never goes through here (`paperplane::Page`).
        #[cfg(feature = "brick")]
        if crate::paperplane::host() {
            return Err("Remote access isn't available on this system.".into());
        }
        if Path::new(DEV_MARKER).exists() {
            return Err("SSH is always on on this developer device.".into());
        }
        let pw = crate::secret::load_or_create(Path::new(PASSWORD_PATH)).map_err(|e| e.to_string())?;
        #[cfg(feature = "brick")]
        if brick_card() {
            std::fs::write(owned_marker(), b"").map_err(|e| e.to_string())?;
            sh("systemctl start sshd", &[])?;
            return Ok(pw);
        }
        // setrootpass writes /storage/.cache/shadow and root.password, which ROCKNIX applies again at
        // every boot (autostart 007-rootpw), so the password stays until the next change.
        sh(". /etc/profile >/dev/null 2>&1; setrootpass \"$1\"", &[&pw])?;
        // setrootpass also adds root to the smbpasswd file smb.conf names, which is ours: put it back.
        let _ = crate::wifi::ensure_share_login(Path::new(crate::wifi::SHARE_DIR));
        std::fs::write(OWNED_MARKER, b"").map_err(|e| e.to_string())?;
        sh("mkdir -p /storage/.cache/services && touch \"$1\" && systemctl start sshd", &[SERVICE_FLAG])?;
        Ok(pw)
    }

    /// Stops sshd (open sessions end with it) and keeps ROCKNIX from starting it at boot.
    #[cfg(not(feature = "brick"))]
    pub fn turn_off() -> Result<(), String> {
        if Path::new(DEV_MARKER).exists() {
            return Err("SSH is always on on this developer device.".into());
        }
        let _ = std::fs::remove_file(OWNED_MARKER);
        // ROCKNIX's boot setting first, under its lock (`system_cfg`), only if it is on; then the service.
        if crate::system_cfg::ssh_enabled(&crate::system_cfg::SystemCfg::rocknix().read()) == Some(true) {
            crate::system_cfg::set("ssh.enabled", "0");
        }
        sh("rm -f \"$1\"; systemctl stop sshd", &[SERVICE_FLAG])
    }

    #[cfg(feature = "brick")]
    pub fn turn_off() -> Result<(), String> {
        if crate::paperplane::host() {
            return paperplane::turn_off();
        }
        if Path::new(DEV_MARKER).exists() {
            return Err("SSH is always on on this developer device.".into());
        }
        let _ = std::fs::remove_file(owned_marker());
        #[cfg(feature = "brick")]
        if brick_card() {
            return sh("systemctl stop sshd", &[]);
        }
        // ROCKNIX's boot setting first, under its lock (`system_cfg`), only if it is on; then the service.
        if crate::system_cfg::ssh_enabled(&crate::system_cfg::SystemCfg::rocknix().read()) == Some(true) {
            crate::system_cfg::set("ssh.enabled", "0");
        }
        sh("rm -f \"$1\"; systemctl stop sshd", &[SERVICE_FLAG])
    }

    pub fn password() -> Option<String> {
        #[cfg(feature = "brick")]
        if crate::paperplane::host() {
            return None;
        }
        crate::secret::load(Path::new(PASSWORD_PATH))
    }
}

#[cfg(not(target_os = "linux"))]
mod imp {
    //! Desktop preview: a switch that remembers its state.
    use super::Mode;
    use std::sync::atomic::{AtomicBool, Ordering};

    static ON: AtomicBool = AtomicBool::new(false);

    pub fn current() -> Mode {
        if ON.load(Ordering::Relaxed) { Mode::On } else { Mode::Off }
    }

    pub fn turn_on() -> Result<String, String> {
        ON.store(true, Ordering::Relaxed);
        Ok("otter-cedar-lamp-315".into())
    }

    pub fn turn_off() -> Result<(), String> {
        ON.store(false, Ordering::Relaxed);
        Ok(())
    }

    pub fn keep_dev_ssh() -> Option<Result<(), String>> {
        None
    }

    pub fn password() -> Option<String> {
        ON.load(Ordering::Relaxed).then(|| "otter-cedar-lamp-315".into())
    }
}

pub use imp::{current, keep_dev_ssh, password, turn_off, turn_on};

#[cfg(test)]
mod tests {
    use super::*;

    /// BaseOS's card runs Remote access and Tailscale with the
    /// Brick card's helpers; ROCKNIX and NextUI's Brick card keep their own ways.
    #[cfg(feature = "brick")]
    #[test]
    fn baseos_and_the_bricks_own_card_run_the_card_helpers() {
        assert!(own_card_in(true, false), "the Brick's own card");
        assert!(own_card_in(false, true), "BaseOS");
        assert!(!own_card_in(false, false), "ROCKNIX, NextUI's Brick card");
    }

    /// PaperPlaneOS has nothing of what the other systems switch SSH with. Its page is the only way there: no call of the
    /// old ones reaches a service, a marker or a stored password, also on an image without the server for it.
    #[cfg(all(target_os = "linux", feature = "brick"))]
    #[test]
    fn paperplane_never_takes_the_other_systems_ways() {
        let tools = crate::testutil::TestDir::new("remote-tools");
        let called = tools.join("called");
        for tool in ["systemctl", "setrootpass", "ppssh"] {
            crate::testutil::write_executable(&tools.join(tool), format!("#!/bin/sh\necho \"$0 $*\" >>'{}'\nexit 1\n", called.display()));
        }
        let path = format!("{}:{}", tools.display(), std::env::var("PATH").unwrap_or_default());
        crate::paperplane::check_hosts_with(|cmd, _| { cmd.env("PATH", &path); }, |host| {
            let called = || {
                let path = std::env::var("PATH").unwrap();
                let log = std::path::Path::new(path.split(':').next().unwrap()).join("called");
                let said = std::fs::read_to_string(&log).unwrap_or_default();
                let _ = std::fs::remove_file(log);
                said
            };
            called();
            assert_eq!(current(), Mode::Off);
            assert_eq!(called().is_empty(), host == "paperplane", "{host}: only the others ask the service");
            if host == "paperplane" {
                assert!(keep_dev_ssh().is_none() && turn_on().is_err() && turn_off().is_err() && password().is_none());
                assert_eq!(called(), "");
            }
        });
    }

    #[test]
    fn the_stored_password_belongs_to_our_switch_and_the_cards_own_ssh() {
        for own_card in [false, true] {
            assert!(takes_our_password(Mode::On, own_card));
            assert!(!takes_our_password(Mode::External, own_card), "someone else's daemon");
        }
        assert!(takes_our_password(Mode::Dev, true), "brick-ssh reads the stored password");
        assert!(!takes_our_password(Mode::Dev, false), "ROCKNIX's sshd asks for root's own");
    }

    #[test]
    fn mode_from_service_state_and_markers() {
        assert_eq!(mode(false, false, false), Mode::Off);
        assert_eq!(mode(true, true, false), Mode::On);
        assert_eq!(mode(true, false, false), Mode::External);
        assert_eq!(mode(false, true, false), Mode::Off, "stale marker, sshd gone");
        assert_eq!(mode(true, false, true), Mode::Dev);
    }

    /// An RG35XX Plus, 14.11.: after an empty battery and a restart sshd was off (port 22 refused), but the page said
    /// "Always on: this is a developer device" and the switch refused. The marker alone is not SSH: a developer device whose
    /// sshd is not running is `DevDown`, which pocket-ui starts and never shows as on.
    #[test]
    fn a_developer_device_without_sshd_is_not_shown_as_on_and_gets_started() {
        assert_eq!(mode(false, false, true), Mode::DevDown, "the dev marker without a running sshd");
        assert_eq!(mode(false, true, true), Mode::DevDown, "a stale switch marker changes nothing");
        assert!(!Mode::DevDown.running(), "the Settings row and the login must not say on");
        assert!(needs_start(Mode::DevDown));
        for m in [Mode::Off, Mode::On, Mode::Dev, Mode::External] {
            assert!(!needs_start(m), "{m:?}: pocket-ui starts sshd by itself only on a developer device");
        }
        // Widened to the whole class: every mode that says SSH is on needs sshd running.
        for (running, owned, dev) in [(false, false, false), (false, true, false), (false, false, true), (false, true, true)] {
            assert!(!mode(running, owned, dev).running(), "{:?} from markers alone", mode(running, owned, dev));
        }
    }
}
