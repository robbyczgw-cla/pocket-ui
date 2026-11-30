//! Who handles the volume keys. On ROCKNIX `input.service` runs `input_sense`, which listens to every input
//! device with `evtest`:
//! - Vol+ and Vol- alone call `volume up|down` (5 % steps, repeating while held) and send a notification.
//! - With a function modifier held they do something else. On SM8250 modifier A is HOME and modifier B is
//!   START (`quirks/platforms/SM8250/070-modifiers`): HOME + Vol = `brightness up|down`, START + Vol =
//!   `ledcontrol` (LEDs on/off), HOME + START + Vol = `wifictl enable|disable`.
//!
//! pocket-ui reads the same key events (without grabbing them), so it never has to change the volume itself
//! when `input_sense` runs, it only draws the on-screen display. For START and SELECT + Vol we want
//! brightness and colour temperature, which pocket-ui does itself (also while a game runs). To keep
//! `input_sense` out of the way, three `system.cfg` keys are set once, as ROCKNIX's own `set_setting` does (under its lock, `system_cfg`):
//!
//! | key | value | effect |
//! |---|---|---|
//! | `key.function.b` | `BTN_S[TE][AL]*` | the glob matches BTN_START and BTN_SELECT, not BTN_SOUTH: both are modifier B |
//! | `key.function.b.up` | `true` | modifier B + Vol+ does nothing (instead of `ledcontrol`) |
//! | `key.function.b.down` | `true` | modifier B + Vol- does nothing (instead of `ledcontrol poweroff`) |
//!
//! So SELECT + Vol no longer changes the volume, and START + Vol no longer flips LEDs. `input_sense` reads
//! these keys when it starts, so `input.service` is restarted once, after they were written. Keys that are
//! already set are left alone. To undo: delete the three lines from `/storage/.config/system/configs/system.cfg`
//! and `systemctl restart input`.

use std::path::Path;
use std::process::{Command, Stdio};

/// Kids Mode (docs/KIDS-MODE.md): ROCKNIX's own answers to buttons, closed while the mode is on. `key.hotkey.a` is L1:
/// L1 + A a screenshot, L1 + X MangoHud, L1 + Y the game guide over the game, L1 + SELECT + START killing the emulator
/// with no save. `key.volume.*` is `volume up|down`, which knows no ceiling: pocket-ui takes those keys itself
/// (`Sys::kids_enter`). A name no key has matches nothing in `input_sense`'s globs. What these keys were before waits in
/// `KIDS_KEEP` until the mode goes off.
pub const KIDS_KEYS: [(&str, &str); 3] = [("key.hotkey.a", "kids-mode-closed"), ("key.volume.up", "kids-mode-closed"), ("key.volume.down", "kids-mode-closed")];
const KIDS_KEEP: &str = "kids-rocknix-keys";

/// `cfg` with the keys closed; what was set for them, as lines for `kids_opened`.
pub fn kids_closed(cfg: &str) -> (String, String) {
    let mut kept = String::new();
    let mut lines: Vec<String> = Vec::new();
    for line in cfg.lines() {
        match line.split_once('=').filter(|(k, _)| KIDS_KEYS.iter().any(|(key, _)| k.trim() == *key)) {
            Some(_) => kept.push_str(&format!("{line}\n")),
            None => lines.push(line.to_string()),
        }
    }
    lines.extend(KIDS_KEYS.iter().map(|(k, v)| format!("{k}={v}")));
    (lines.join("\n") + "\n", kept)
}

/// `cfg` with the keys as they were before `kids_closed`.
pub fn kids_opened(cfg: &str, kept: &str) -> String {
    let mut out = String::new();
    for line in cfg.lines().filter(|l| !l.split_once('=').is_some_and(|(k, _)| KIDS_KEYS.iter().any(|(key, _)| k.trim() == *key))).chain(kept.lines()) {
        out.push_str(line);
        out.push('\n');
    }
    out
}

/// Closes or opens them in system.cfg and restarts `input.service` if that changed anything. Slow: call it from a thread.
/// Does nothing where `input_sense` doesn't run; a start with the mode off opens what a crash may have left closed.
pub fn kids_keys(on: bool, data_dir: &Path) -> Result<bool, String> {
    if !rocknix_handles_volume(Path::new("/")) {
        return Ok(false);
    }
    kids_keys_at(on, data_dir, Path::new(crate::standalone::SYSTEM_CFG), || {
        let _ = Command::new("systemctl").args(["restart", "input.service"]).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).status();
    })
}

fn kids_keys_at(on: bool, data_dir: &Path, cfg_path: &Path, restart: impl FnOnce()) -> Result<bool, String> {
    let keep = data_dir.join(KIDS_KEEP);
    let mut changed = false;
    crate::system_cfg::SystemCfg::at(cfg_path)
        .edit(|old| {
            let closed = KIDS_KEYS.iter().all(|(k, v)| old.lines().any(|l| l == format!("{k}={v}")));
            if closed == on {
                return None;
            }
            changed = true;
            if on {
                let (new, kept) = kids_closed(old);
                let _ = crate::fsutil::write_atomic(&keep, kept.as_bytes());
                Some(new)
            } else {
                let kept = std::fs::read_to_string(&keep).unwrap_or_default();
                let _ = std::fs::remove_file(&keep);
                Some(kids_opened(old, &kept))
            }
        })
        .map_err(|e| e.to_string())?;
    if changed { restart(); }
    Ok(changed)
}

/// ROCKNIX's own switch for its fake standby. `input_sense` runs `rocknix-fake-suspend power` on every press of the
/// power key; with `system.suspendmode=off` (set by ROCKNIX on SM8550/SM8650, by us on the RG556) that script turns
/// the backlight off, parks CPUs 1-7 and runs `evtest --grab` on every input device, beside pocket-ui's own power
/// handling: pocket-ui then gets no key at all, not even the power key (RG556 29.11.2026, three freezes right after
/// "power key held, power menu"; the Odin 2's "fake standby"). The script reads this key at every run and exits at
/// once when it is `0`.
pub const FAKE_SUSPEND_KEY: &str = "system.suspend.enable";
const FAKE_SUSPEND_SCRIPT: &str = "usr/bin/rocknix-fake-suspend";
/// The script's own flag while its power standby is on (input grabbed): then nothing is written, so the next press can
/// still end it the script's way.
const FAKE_SUSPEND_ACTIVE: [&str; 2] = ["var/run/power-fake-suspend-active.flag", "var/run/lid-closed.flag"];
/// In the data folder: pocket-ui switched the fake standby off. The launcher (`deploy/run-pocket-ui.sh`,
/// `fake_standby_back`) switches it on again before EmulationStation takes over, which needs it on SM8550/SM8650.
pub const FAKE_SUSPEND_NOTE: &str = "rocknix-fake-suspend-off";

/// Switches ROCKNIX's fake standby off in system.cfg (`system.suspend.enable=0`, under ROCKNIX's lock) where the
/// script exists, once pocket-ui holds the power key itself (`sleep`'s logind inhibitor). True when it wrote the key.
/// A file read and maybe a write: call it from a thread. Never under the mock (a test must not edit the machine).
pub fn fake_suspend_off() -> bool {
    if crate::proc::mock() {
        return false;
    }
    match fake_suspend_off_at(Path::new("/"), &crate::system_cfg::SystemCfg::rocknix(), &crate::shutdown_log::default_dir()) {
        Ok(wrote) => {
            if wrote {
                println!("sleep: ROCKNIX's fake standby off ({FAKE_SUSPEND_KEY}=0): pocket-ui has the power key");
            }
            wrote
        }
        Err(e) => {
            eprintln!("sleep: couldn't switch ROCKNIX's fake standby off: {e}");
            false
        }
    }
}

fn fake_suspend_off_at(root: &Path, cfg: &crate::system_cfg::SystemCfg, data_dir: &Path) -> std::io::Result<bool> {
    if !root.join(FAKE_SUSPEND_SCRIPT).exists() || cfg.get(FAKE_SUSPEND_KEY).as_deref() == Some("0") {
        return Ok(false);
    }
    if FAKE_SUSPEND_ACTIVE.iter().any(|f| root.join(f).exists()) {
        println!("sleep: ROCKNIX's fake standby is on right now; left to it (its next power press ends it)");
        return Ok(false);
    }
    // The note first: a crash between the two leaves at worst a note the launcher clears for nothing.
    std::fs::create_dir_all(data_dir)?;
    std::fs::write(data_dir.join(FAKE_SUSPEND_NOTE), "system.suspend.enable=0 set by pocket-ui\n")?;
    cfg.set(FAKE_SUSPEND_KEY, "0")?;
    Ok(true)
}

pub const KEYS: [(&str, &str); 3] = [
    ("key.function.b", "BTN_S[TE][AL]*"),
    ("key.function.b.up", "true"),
    ("key.function.b.down", "true"),
];

/// True if a process named `input_sense` runs (`/proc/<pid>/comm`; `root` is "/" except in tests).
pub fn rocknix_handles_volume(root: &Path) -> bool {
    process_runs(root, "input_sense")
}

/// True if a process whose `/proc/<pid>/comm` is `comm` runs (`root` is "/" except in tests).
pub fn process_runs(root: &Path, comm: &str) -> bool {
    std::fs::read_dir(root.join("proc")).into_iter().flatten().flatten().any(|e| {
        e.file_name().to_string_lossy().bytes().all(|b| b.is_ascii_digit())
            && std::fs::read_to_string(e.path().join("comm")).is_ok_and(|c| c.trim() == comm)
    })
}

/// The keys of `KEYS` whose current value (as returned by `get`) is empty.
pub fn missing(get: impl Fn(&str) -> String) -> Vec<(&'static str, &'static str)> {
    KEYS.iter().copied().filter(|(k, _)| get(k).trim().is_empty()).collect()
}

fn shell(script: &str, args: &[&str]) -> Option<String> {
    let out = Command::new("bash")
        .arg("-c")
        .arg(script)
        .arg("fn_keys")
        .args(args)
        .stdin(Stdio::null())
        .stderr(Stdio::null())
        .output()
        .ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Writes the missing keys and restarts `input.service` if anything changed. Returns what was written.
/// Slow (shell and systemctl): call it from a thread. Does nothing unless `input_sense` is running.
pub fn ensure() -> Result<Vec<&'static str>, String> {
    if !rocknix_handles_volume(Path::new("/")) {
        return Ok(Vec::new());
    }
    let get = |key: &str| shell(r#". /etc/profile.d/001-functions; get_setting "$1""#, &[key]).unwrap_or_default();
    // If modifier B is something the owner chose, SELECT + Vol keeps its old meaning; touch nothing.
    let b = get(KEYS[0].0);
    if !b.trim().is_empty() && b.trim() != KEYS[0].1 {
        return Err(format!("key.function.b is {}: left alone", b.trim()));
    }
    let todo = missing(get);
    for (key, value) in &todo {
        // Under ROCKNIX's lock, as its set_setting (`system_cfg`).
        crate::system_cfg::SystemCfg::rocknix().set(key, value).map_err(|e| format!("couldn't write {key}: {e}"))?;
    }
    if !todo.is_empty() {
        let restarted = Command::new("systemctl")
            .args(["restart", "input"])
            .stdin(Stdio::null())
            .status()
            .map_err(|e| e.to_string())?;
        if !restarted.success() {
            return Err("wrote the keys, but `systemctl restart input` failed: they apply at the next start".into());
        }
    }
    Ok(todo.into_iter().map(|(k, _)| k).collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    #[test]
    fn the_modifier_glob_matches_start_and_select_but_not_the_face_buttons() {
        // The pattern input_sense builds: '*('${KEYB_MODIFIER}'), value *' used as a case glob.
        fn glob(pattern: &str, text: &str) -> bool {
            // tiny matcher for the pieces used here: literal, [..] sets and *
            fn m(p: &[u8], t: &[u8]) -> bool {
                match p.first() {
                    None => t.is_empty(),
                    Some(b'*') => (0..=t.len()).any(|i| m(&p[1..], &t[i..])),
                    Some(b'[') => {
                        let end = p.iter().position(|c| *c == b']').unwrap();
                        !t.is_empty() && p[1..end].contains(&t[0]) && m(&p[end + 1..], &t[1..])
                    }
                    Some(c) => !t.is_empty() && t[0] == *c && m(&p[1..], &t[1..]),
                }
            }
            m(pattern.as_bytes(), text.as_bytes())
        }
        let pattern = format!("*({}), value *", KEYS[0].1);
        let line = |name: &str| format!("Event: time 1.0, type 1 (EV_KEY), code 1 ({name}), value 1");
        assert!(glob(&pattern, &line("BTN_START")));
        assert!(glob(&pattern, &line("BTN_SELECT")));
        for other in ["BTN_SOUTH", "BTN_EAST", "BTN_MODE", "BTN_TL", "BTN_THUMBL", "KEY_VOLUMEUP"] {
            assert!(!glob(&pattern, &line(other)), "{other}");
        }
    }

    #[test]
    fn only_unset_keys_are_written() {
        assert_eq!(missing(|_| String::new()).len(), 3);
        let set = |k: &str| if k == "key.function.b" { "BTN_S[TE][AL]*".to_string() } else { String::new() };
        assert_eq!(missing(set), [KEYS[1], KEYS[2]]);
        assert!(missing(|k| KEYS.iter().find(|(n, _)| *n == k).unwrap().1.to_string()).is_empty());
    }

    #[test]
    fn kids_mode_closes_rocknix_keys_and_gives_them_back_as_they_were() {
        let cfg = "a=1\nkey.hotkey.a=BTN_MODE\nkey.function.b=x\n";
        let (closed, kept) = kids_closed(cfg);
        assert!(closed.contains("key.hotkey.a=kids-mode-closed\n") && closed.contains("key.volume.up=kids-mode-closed\n") && closed.contains("key.volume.down=kids-mode-closed\n"), "{closed}");
        assert!(!closed.contains("BTN_MODE"));
        assert_eq!(kept, "key.hotkey.a=BTN_MODE\n");
        let opened = kids_opened(&closed, &kept);
        assert!(opened.contains("a=1\n") && opened.contains("key.function.b=x\n") && opened.contains("key.hotkey.a=BTN_MODE\n"), "{opened}");
        assert!(!opened.contains("kids-mode-closed"));
        // Nothing set before: nothing stays.
        let (closed, kept) = kids_closed("a=1\n");
        assert_eq!(kids_opened(&closed, &kept), "a=1\n");
    }

    /// RG556 29.11.2026: with `system.suspendmode=off` every power press ran ROCKNIX's fake standby, which grabbed every
    /// input device: pocket-ui froze with its power menu open. Where the script exists the key goes to 0 (once, the
    /// rest of the file kept); elsewhere (dArkOS, the Brick, no script) nothing is written.
    #[test]
    fn rocknix_fake_standby_is_switched_off_only_where_it_exists() {
        let root = crate::testutil::TestDir::new("fake-suspend");
        let cfg_path = root.join("system.cfg");
        std::fs::write(&cfg_path, "system.suspendmode=off\nsystem.suspend.enable=1\nwifi.enabled=1\n").unwrap();
        let cfg = crate::system_cfg::SystemCfg::at(&cfg_path);
        let data = root.join("data");
        assert!(!fake_suspend_off_at(&root, &cfg, &data).unwrap(), "no script: nothing to switch off");
        assert_eq!(cfg.get(FAKE_SUSPEND_KEY).as_deref(), Some("1"));
        std::fs::create_dir_all(root.join("usr/bin")).unwrap();
        std::fs::write(root.join(FAKE_SUSPEND_SCRIPT), "#!/bin/sh\n").unwrap();
        // The script's standby is on right now (input grabbed): left to it.
        std::fs::create_dir_all(root.join("var/run")).unwrap();
        for flag in FAKE_SUSPEND_ACTIVE {
            std::fs::write(root.join(flag), "").unwrap();
            assert!(!fake_suspend_off_at(&root, &cfg, &data).unwrap(), "{flag}");
            std::fs::remove_file(root.join(flag)).unwrap();
        }
        assert!(fake_suspend_off_at(&root, &cfg, &data).unwrap());
        assert!(data.join(FAKE_SUSPEND_NOTE).exists(), "the launcher's note that it was us");
        let text = std::fs::read_to_string(&cfg_path).unwrap();
        assert_eq!(cfg.get(FAKE_SUSPEND_KEY).as_deref(), Some("0"), "{text}");
        assert!(text.contains("system.suspendmode=off") && text.contains("wifi.enabled=1"), "the rest stays: {text}");
        assert_eq!(text.matches("system.suspend.enable=").count(), 1, "{text}");
        assert!(!fake_suspend_off_at(&root, &cfg, &data).unwrap(), "already off: not written again");
        // A file without the key (ROCKNIX's default is on) gets it too.
        std::fs::write(&cfg_path, "system.suspendmode=off\n").unwrap();
        assert!(fake_suspend_off_at(&root, &cfg, &data).unwrap());
        assert_eq!(cfg.get(FAKE_SUSPEND_KEY).as_deref(), Some("0"));
    }

    #[test]
    fn input_sense_is_found_by_its_process_name() {
        let root = TestDir::new("fnkeys");
        std::fs::create_dir_all(root.join("proc/123")).unwrap();
        std::fs::write(root.join("proc/123/comm"), "bash\n").unwrap();
        assert!(!rocknix_handles_volume(&root));
        std::fs::create_dir_all(root.join("proc/456")).unwrap();
        std::fs::write(root.join("proc/456/comm"), "input_sense\n").unwrap();
        assert!(rocknix_handles_volume(&root));
        assert!(!rocknix_handles_volume(&root.join("nothing")));
    }
    #[test]
    fn file_source_rule_kids_key_restore() {
        let d=TestDir::new("kids-keys-file-rule");
        let cfg=d.join("system.cfg"); let keep=d.join(KIDS_KEEP);
        let original="a=1\nkey.hotkey.a=BTN_MODE\nkey.volume.up=custom-up\n";
        let (closed,kept)=kids_closed(original);
        for (label,bytes) in crate::file_faults::faults(kept.as_bytes()) {
            std::fs::write(&cfg,&closed).unwrap(); let _=std::fs::remove_file(&keep);
            if let Some(bytes)=bytes { std::fs::write(&keep,bytes).unwrap(); }
            let restarted=std::cell::Cell::new(false);
            assert!(kids_keys_at(false,&d,&cfg,||restarted.set(true)).unwrap(),"{label}");
            assert!(restarted.get()); assert!(!keep.exists());
            let reopened=std::fs::read_to_string(&cfg).unwrap();
            assert!(reopened.contains("a=1\n"),"{label}: {reopened}");
            assert!(!reopened.contains("kids-mode-closed"),"{label}: {reopened}");
            if label=="valid" { assert_eq!(reopened,original); }
        }
    }

}
