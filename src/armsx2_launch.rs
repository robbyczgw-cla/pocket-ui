//! PlayStation 2 games start straight into the game and end straight back on the shelf (Mini V2, 05.12.2026).
//!
//! ROCKNIX's `start_armsx2.sh` ends in `armsx2-qt -bigpicture -fullscreen <game>`. That shows ARMSX2's Big Picture
//! main menu (Game List, Start Game, Settings, Exit) until the VM runs, and after Quit its desktop game list until the
//! second SIGTERM of `standalone::quit_plan` ends the process. pocket-ui keeps runemu.sh and ROCKNIX's script around
//! the game (the per-game INI lines Options relies on, `set_kill`, the cores, the governor, Turnip) and swaps only the
//! flags of that line for `-batch -nogui -fullscreen` (PCSX2's own: no main window, the process ends with the VM).
//!
//! `prepare` makes the copy from the installed script at every start (ROCKNIX's changes come along) and names it in
//! the command's environment. The process that execs runemu.sh (the controller bridge, `pad::bridge`, or `spawn_game`
//! itself) calls `bind_before_exec`: in the forked child, just before the exec, it gets a mount namespace of its own
//! (`slave`: cards and USB sticks mounted meanwhile still show up in it) with the copy bound over
//! `/usr/bin/start_armsx2.sh`. Only this game's processes see it; nothing on the card changes. No extra process, no
//! second start: runemu.sh is exec'd once whatever happens, and a step that fails (no root, a kernel without mount
//! namespaces) only means it runs ROCKNIX's script as it is, as before. Same on every ROCKNIX card that plays PS2
//! (Snapdragon and RK3566: ROCKNIX's package only fills in the GPU lines).

use std::ffi::{CString, OsStr};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::process::CommandExt;
use std::path::Path;
use std::process::Command;

/// ROCKNIX's launcher, which runemu.sh runs for the core `armsx2-sa`.
pub const SCRIPT: &str = "/usr/bin/start_armsx2.sh";
/// pocket-ui's copy with the flags swapped, in RAM (written at every PS2 start).
pub const COPY: &str = "/run/pocket-ui/start_armsx2.sh";
/// Carries the copy's path from `prepare` to `bind_before_exec` (through the controller bridge's environment); the
/// game's own processes never see it.
pub const BIND_ENV: &str = "POCKETUI_ARMSX2_SCRIPT";

/// The line's flags in ROCKNIX's script (20261001, 20261101 and the newer package) and what replaces them.
const STOCK: &str = "armsx2-qt -bigpicture -fullscreen ";
const DIRECT: &str = "armsx2-qt -batch -nogui -fullscreen ";

/// ROCKNIX's script with ARMSX2's menus left out; None when the line isn't there exactly once.
pub fn direct(script: &str) -> Option<String> {
    (script.matches(STOCK).count() == 1).then(|| script.replacen(STOCK, DIRECT, 1))
}

/// Writes the copy and names it in `runemu`'s environment, or says in the log why ARMSX2 starts as ROCKNIX's script
/// has it (another script, no room in /run).
pub fn prepare(runemu: &mut Command) -> bool {
    match prepare_at(Path::new(SCRIPT), Path::new(COPY)) {
        Ok(()) => {
            println!("ps2: ARMSX2 straight into the game (-batch -nogui)");
            runemu.env(BIND_ENV, COPY);
            true
        }
        Err(why) => {
            println!("ps2: ARMSX2 with ROCKNIX's script as it is ({why})");
            false
        }
    }
}

fn prepare_at(script: &Path, copy: &Path) -> Result<(), String> {
    let stock = std::fs::read_to_string(script).map_err(|e| format!("{}: {e}", script.display()))?;
    let ours = direct(&stock).ok_or_else(|| format!("{} has no `{}` line", script.display(), STOCK.trim_end()))?;
    write_script(copy, &ours).map_err(|e| format!("{}: {e}", copy.display()))
}

/// The copy keeps the script's mode (runemu.sh runs it through bash, so only reading matters; 0755 like ROCKNIX's).
fn write_script(path: &Path, text: &str) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    crate::fsutil::write_atomic(path, text.as_bytes())?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
}

/// For the command that execs runemu.sh: when `prepare` named a copy (in `cmd`'s environment, or this process's own
/// for the controller bridge), bind it over ROCKNIX's script in the child just before the exec. The variable is left
/// out of the child's environment either way.
pub fn bind_before_exec(cmd: &mut Command) {
    let named = cmd.get_envs().find(|(k, _)| *k == OsStr::new(BIND_ENV)).map(|(_, v)| v.map(OsStr::to_os_string));
    let copy = match named {
        Some(v) => v,
        None => std::env::var_os(BIND_ENV),
    };
    cmd.env_remove(BIND_ENV);
    if let Some(copy) = copy {
        bind_before_exec_at(cmd, &copy, Path::new(SCRIPT), PS2_NOTES);
    }
}

/// The lines the child writes to stderr when it starts with ROCKNIX's script as it is: no namespace, the bind failed.
pub(crate) type Notes = (&'static [u8], &'static [u8]);
const PS2_NOTES: Notes = (
    b"ps2: no mount namespace; ARMSX2 starts with ROCKNIX's script as it is\n",
    b"ps2: the bind failed; ARMSX2 starts with ROCKNIX's script as it is\n",
);

/// What the child does between fork and exec: only system calls on strings made beforehand (async-signal-safe).
/// The bind happens only once the namespace is the child's own and no longer shares mounts back to the system's.
/// Also Dolphin's Continue start (`dolphin_launch`) binds its copy this way.
pub(crate) fn bind_before_exec_at(cmd: &mut Command, copy: &OsStr, target: &Path, notes: Notes) {
    let (Ok(src), Ok(dst)) = (CString::new(copy.as_bytes()), CString::new(target.as_os_str().as_bytes())) else { return };
    let root = c"/";
    // SAFETY: the closure runs in the forked child before exec and calls only unshare(2), mount(2) and write(2) on
    // pointers to strings owned by the closure.
    unsafe {
        cmd.pre_exec(move || {
            let own = libc::unshare(libc::CLONE_NEWNS) == 0
                && libc::mount(std::ptr::null(), root.as_ptr(), std::ptr::null(), libc::MS_SLAVE | libc::MS_REC, std::ptr::null()) == 0;
            let note: &[u8] = if !own {
                notes.0
            } else if libc::mount(src.as_ptr(), dst.as_ptr(), std::ptr::null(), libc::MS_BIND, std::ptr::null()) != 0 {
                notes.1
            } else {
                b""
            };
            if !note.is_empty() {
                libc::write(2, note.as_ptr().cast(), note.len());
            }
            Ok(())
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    /// The end of ROCKNIX's script as 20261001 ships it (and its newer package, which only adds lines above).
    const ROCKNIX_TAIL: &str = "#Set QT enviornment to wayland\n  export QT_QPA_PLATFORM=wayland\n\n#Run ARMSX2 emulator\n  export SDL_AUDIODRIVER=pulseaudio\n  set_kill set \"-9 armsx2-qt\"\n  ${EMUPERF} /usr/share/armsx2-sa/armsx2-qt -bigpicture -fullscreen \"${1}\"\n";

    #[test]
    fn rocknix_line_loses_the_big_picture_menu_and_keeps_everything_else() {
        let script = format!("#!/bin/bash\n. /etc/profile\nsed -i '/^OsdShowFPS =/c\\OsdShowFPS = true' x.ini\n{ROCKNIX_TAIL}");
        let ours = direct(&script).expect("the 20261001 line is found");
        assert!(ours.contains("${EMUPERF} /usr/share/armsx2-sa/armsx2-qt -batch -nogui -fullscreen \"${1}\""), "{ours}");
        assert!(!ours.contains("-bigpicture"), "no Big Picture main menu before the game");
        assert_eq!(ours.replace(DIRECT, STOCK), script, "nothing else of ROCKNIX's script changes (INI lines, set_kill, cores)");
    }

    /// The script's end per chip family: ROCKNIX's package only fills in `@GRAPHICS@` (Panfrost's GL override on
    /// RK3566, nothing on Snapdragon, which points Vulkan at ARMSX2's Turnip instead); the launch line is the same.
    const FAMILIES: [(&str, &str); 2] = [
        (
            "Snapdragon (SM8250/SM8550, 20261001)",
            "ARMSX2_ICD=\"/usr/share/armsx2-sa/turnip/freedreno_icd.aarch64.json\"\nif [ -f \"${ARMSX2_ICD}\" ] && [ \"${VKDRIVER}\" != \"system\" ]; then\n  export VK_DRIVER_FILES=\"${ARMSX2_ICD}\"\nfi\n",
        ),
        ("RK3566 (20261101)", "#Graphic driver fixes\nexport MESA_GL_VERSION_OVERRIDE=3.3 MESA_GLSL_VERSION_OVERRIDE=330\n"),
    ];

    #[test]
    fn every_family_that_plays_ps2_starts_straight_into_the_game() {
        for (family, graphics) in FAMILIES {
            let d = TestDir::new("armsx2-launch-family");
            let (script, copy) = (d.join("start_armsx2.sh"), d.join("run/start_armsx2.sh"));
            std::fs::write(&script, format!("#!/bin/bash\n. /etc/profile\n{graphics}{ROCKNIX_TAIL}")).unwrap();
            prepare_at(&script, &copy).unwrap_or_else(|e| panic!("{family}: {e}"));
            let ours = std::fs::read_to_string(&copy).unwrap();
            assert!(ours.contains(DIRECT) && !ours.contains("-bigpicture"), "{family}");
            assert!(ours.contains(graphics), "{family}: its graphics lines stay");
        }
    }

    #[test]
    fn another_rocknix_script_is_left_as_it_is() {
        assert_eq!(direct("/usr/share/armsx2-sa/armsx2-qt -fullscreen \"$1\"\n"), None, "a line we don't know");
        assert_eq!(direct(&format!("{ROCKNIX_TAIL}{ROCKNIX_TAIL}")), None, "two of them: not sure which one runs");
        let d = TestDir::new("armsx2-launch-other");
        let (script, copy) = (d.join("start_armsx2.sh"), d.join("copy.sh"));
        std::fs::write(&script, "armsx2-qt -fullscreen \"$1\"\n").unwrap();
        assert!(prepare_at(&script, &copy).is_err());
        assert!(prepare_at(&d.join("missing.sh"), &copy).is_err(), "no ROCKNIX script");
        assert!(!copy.exists(), "no copy written for a start that doesn't use it");
    }

    /// The game's process sees the copy where ROCKNIX's script is when the namespace can be made (root with mount
    /// rights, as on ROCKNIX); without them (a test run without those rights) it sees ROCKNIX's script and starts all
    /// the same, once. Either way the rest of the system keeps ROCKNIX's script.
    #[test]
    fn the_game_sees_the_copy_and_nothing_else_changes() {
        let d = TestDir::new("armsx2-launch-bind");
        let (target, copy) = (d.join("start_armsx2.sh"), d.join("copy.sh"));
        std::fs::write(&target, "stock\n").unwrap();
        std::fs::write(&copy, "direct\n").unwrap();
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", r#"echo "env ${POCKETUI_ARMSX2_SCRIPT-unset}"; cat "$1""#, "sh", &target.to_string_lossy()]);
        cmd.env(BIND_ENV, &copy).env_remove(BIND_ENV);
        bind_before_exec_at(&mut cmd, copy.as_os_str(), &target, PS2_NOTES);
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "{out:?}");
        let (stdout, err) = (String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        let mut lines = stdout.lines();
        assert_eq!(lines.next(), Some("env unset"), "the game's processes never see the variable");
        let seen = lines.next();
        if err.contains("no mount namespace") || err.contains("the bind failed") {
            assert_eq!(seen, Some("stock"), "without the namespace: ROCKNIX's script, the game still starts");
        } else {
            assert_eq!(seen, Some("direct"), "{err}");
        }
        assert_eq!(lines.next(), None, "started once");
        assert_eq!(std::fs::read_to_string(&target).unwrap(), "stock\n", "outside the game: ROCKNIX's script");
    }

    /// `bind_before_exec` reads the name from the command (unbridged) and takes it out of the game's environment.
    #[test]
    fn the_name_is_taken_out_of_the_game_environment() {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", r#"echo "${POCKETUI_ARMSX2_SCRIPT-unset}""#]).env(BIND_ENV, "/nonexistent/copy.sh");
        bind_before_exec(&mut cmd);
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "a copy that can't be bound still starts the game: {out:?}");
        assert_eq!(String::from_utf8_lossy(&out.stdout), "unset\n");
        let mut plain = Command::new("/bin/true");
        bind_before_exec(&mut plain);
        assert!(plain.status().unwrap().success(), "without a name: nothing happens");
    }

    #[test]
    fn prepare_names_the_copy_for_the_bridge_and_keeps_the_game_arguments() {
        let d = TestDir::new("armsx2-launch-prep");
        let (script, copy) = (d.join("start_armsx2.sh"), d.join("run/start_armsx2.sh"));
        std::fs::write(&script, ROCKNIX_TAIL).unwrap();
        prepare_at(&script, &copy).unwrap();
        let written = std::fs::read_to_string(&copy).unwrap();
        assert!(written.contains(DIRECT) && !written.contains("-bigpicture"));
        // The bridge copies the environment of the command it wraps (`pad::bridge::wrap`), so the name reaches it.
        let mut runemu = Command::new("/usr/bin/runemu.sh");
        runemu.arg("/storage/roms/ps2/SSX 3 (USA).chd").arg("-Pps2").env(BIND_ENV, &copy);
        let wrapped = crate::pad::bridge::wrap(&runemu).unwrap();
        assert!(wrapped.get_envs().any(|(k, v)| k == OsStr::new(BIND_ENV) && v == Some(copy.as_os_str())));
        let args: Vec<_> = wrapped.get_args().collect();
        assert_eq!(args[1..], [OsStr::new("/usr/bin/runemu.sh"), OsStr::new("/storage/roms/ps2/SSX 3 (USA).chd"), OsStr::new("-Pps2")], "runemu.sh first, the game as before");
    }
}
