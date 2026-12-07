//! A GameCube or Wii Continue starts Dolphin straight on the player's moment (Mini V2, 06.12.2026).
//!
//! Until now Dolphin booted the game and pocket-ui pressed the load chord once its window had been up for a few seconds
//! (`standalone::resume`): the player watched the game's intro for about 8.5 s, took it for a fresh start, and quit
//! before the moment loaded (Mario Kart: Double Dash!!, Retro Track GP and Beach Spikers on a Mini V2, 06.12.2026).
//!
//! Dolphin's own command line has `-s <file>` ("load the initial save state"): its CPU thread loads the file before the
//! first emulated frame. ROCKNIX's `start_dolphin_gc.sh` and `start_dolphin_wii.sh` end in
//! `${EMUPERF} /usr/bin/${DOLPHIN_CORE} ${CMD} -e "${1}"` and pass nothing more, so pocket-ui does what it does for
//! PS2 (`armsx2_launch`): `prepare` writes a copy of the installed script at every Continue start with
//! `-s "$POCKETUI_DOLPHIN_STATE"` added to that line, names the copy and the state in the command's environment, and the
//! process that execs runemu.sh binds the copy over ROCKNIX's script in a mount namespace of the game's own
//! (`armsx2_launch::bind_before_exec_at`). Nothing on the card changes. A step that fails (another script, no room in
//! /run, no namespace) only means ROCKNIX's script runs as it is and the load chord does the work, as before.
//!
//! Whether Dolphin read the state is still watched (`standalone::BootWatch`): a start that wasn't confirmed falls back to
//! the load chord, and after that to the notice that the Continue didn't load.

use std::ffi::OsStr;
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};
use std::process::Command;

/// ROCKNIX's launchers, which runemu.sh runs for GameCube (and Triforce) and for Wii.
pub const GC_SCRIPT: &str = "/usr/bin/start_dolphin_gc.sh";
pub const WII_SCRIPT: &str = "/usr/bin/start_dolphin_wii.sh";
/// pocket-ui's copies live here, in RAM, under the name of the script they stand in for.
const COPY_DIR: &str = "/run/pocket-ui";
/// Carries the copy's path from `prepare` to `bind_before_exec` (through the controller bridge's environment); the
/// game's own processes never see it.
pub const BIND_ENV: &str = "POCKETUI_DOLPHIN_SCRIPT";
/// The state Dolphin starts on; the copy reads it, so a path with spaces, brackets or quotes needs no quoting of ours.
pub const STATE_ENV: &str = "POCKETUI_DOLPHIN_STATE";

/// The launch line in ROCKNIX's scripts (GameCube and Wii, 2026 packages) and what replaces it. Without the variable
/// the copy runs exactly ROCKNIX's line.
const STOCK: &str = "/usr/bin/${DOLPHIN_CORE} ${CMD} -e \"${1}\"";
const DIRECT: &str = "/usr/bin/${DOLPHIN_CORE} ${CMD} ${POCKETUI_DOLPHIN_STATE:+-s \"${POCKETUI_DOLPHIN_STATE}\"} -e \"${1}\"";

/// ROCKNIX's script for `system`; None for a system that doesn't start through one of them here.
pub fn script_for(system: &str) -> Option<&'static str> {
    match system {
        "gamecube" => Some(GC_SCRIPT),
        "wii" => Some(WII_SCRIPT),
        _ => None,
    }
}

/// ROCKNIX's script starting Dolphin on `$POCKETUI_DOLPHIN_STATE`; None unless exactly one line is ROCKNIX's launch
/// line itself (`${EMUPERF} ` and STOCK, nothing else but indentation: not inside an `eval` or a string).
pub fn direct(script: &str) -> Option<String> {
    let launch = |line: &str| line.trim().strip_prefix("${EMUPERF} ") == Some(STOCK);
    if script.lines().filter(|l| launch(l)).count() != 1 {
        return None;
    }
    Some(script.split_inclusive('\n').map(|l| if launch(l) { l.replacen(STOCK, DIRECT, 1) } else { l.to_string() }).collect())
}

/// Writes the copy for `system` and names it and `state` in `runemu`'s environment, or says in the log why Dolphin
/// starts as ROCKNIX's script has it (the load chord then loads the Continue, as before).
pub fn prepare(runemu: &mut Command, system: &str, state: &Path) -> bool {
    let Some(script) = script_for(system) else { return false };
    let copy = copy_for(script);
    match prepare_at(Path::new(script), &copy) {
        Ok(()) => {
            println!("dolphin: starting on the Continue (-s)");
            runemu.env(BIND_ENV, &copy).env(STATE_ENV, state);
            true
        }
        Err(why) => {
            println!("dolphin: ROCKNIX's script as it is, the Continue loads once the game runs ({why})");
            false
        }
    }
}

fn copy_for(script: &str) -> PathBuf {
    Path::new(COPY_DIR).join(Path::new(script).file_name().unwrap_or_default())
}

fn prepare_at(script: &Path, copy: &Path) -> Result<(), String> {
    let stock = std::fs::read_to_string(script).map_err(|e| format!("{}: {e}", script.display()))?;
    let ours = direct(&stock).ok_or_else(|| format!("{} has no `{STOCK}` line", script.display()))?;
    write_script(copy, &ours).map_err(|e| format!("{}: {e}", copy.display()))
}

/// The copy keeps the script's mode (runemu.sh runs it through bash, so only reading matters; 0755 like ROCKNIX's).
fn write_script(path: &Path, text: &str) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    crate::fsutil::write_atomic(path, text.as_bytes())?;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))
}

/// ROCKNIX's script a copy stands in for: only one of ours in /run/pocket-ui, named like GC_SCRIPT or WII_SCRIPT.
fn target_of(copy: &OsStr) -> Option<&'static str> {
    let copy = Path::new(copy);
    if copy.parent() != Some(Path::new(COPY_DIR)) {
        return None;
    }
    [GC_SCRIPT, WII_SCRIPT].into_iter().find(|s| Path::new(s).file_name() == copy.file_name())
}

/// For the command that execs runemu.sh: when `prepare` named a copy (in `cmd`'s environment, or this process's own
/// for the controller bridge), bind it over ROCKNIX's script in the child just before the exec. The copy's name is
/// left out of the child's environment either way; the state's name stays (the copy reads it).
pub fn bind_before_exec(cmd: &mut Command) {
    let named = cmd.get_envs().find(|(k, _)| *k == OsStr::new(BIND_ENV)).map(|(_, v)| v.map(OsStr::to_os_string));
    let copy = match named {
        Some(v) => v,
        None => std::env::var_os(BIND_ENV),
    };
    cmd.env_remove(BIND_ENV);
    let Some(copy) = copy else { return };
    match target_of(&copy) {
        Some(target) => crate::armsx2_launch::bind_before_exec_at(cmd, &copy, Path::new(target), NOTES),
        None => eprintln!("dolphin: {} is no copy of ours; ROCKNIX's script as it is", String::from_utf8_lossy(copy.as_bytes())),
    }
}

const NOTES: crate::armsx2_launch::Notes = (
    b"dolphin: no mount namespace; ROCKNIX's script as it is, the Continue loads once the game runs\n",
    b"dolphin: the bind failed; ROCKNIX's script as it is, the Continue loads once the game runs\n",
);

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;

    /// The end of ROCKNIX's start_dolphin_gc.sh as the Mini V2's image ships it (start_dolphin_wii.sh ends the same).
    const GC_TAIL: &str = "  echo \"WPC set to: ${WPC}\"\n  echo \"Launching /usr/bin/${DOLPHIN_CORE} ${CMD} -e ${1}\"\n\n# Run Dolphin emulator\n  ${EMUPERF} /usr/bin/${DOLPHIN_CORE} ${CMD} -e \"${1}\"\n";
    /// ROCKNIX's newer package (next, December 2026): placeholders filled in at build time, the same launch line.
    const WII_TAIL: &str = "if [ ${DOLPHIN_CORE} = \"dolphin-emu\" ]; then\n  CMD=\"-b -a ${AUDIO_BACKEND}\"\nelse\n  CMD=\"-p @DOLPHIN_BACKEND@ -a ${AUDIO_BACKEND}\"\nfi\n  echo \"Launching /usr/bin/${DOLPHIN_CORE} ${CMD} -e ${1}\"\n  ${EMUPERF} /usr/bin/${DOLPHIN_CORE} ${CMD} -e \"${1}\"\n";

    #[test]
    fn rocknix_line_gets_the_state_and_keeps_everything_else() {
        for tail in [GC_TAIL, WII_TAIL] {
            let script = format!("#!/bin/bash\n. /etc/profile\nset_kill set \"-9 ${{DOLPHIN_CORE}}\"\n{tail}");
            let ours = direct(&script).expect("the launch line is found");
            assert!(ours.contains("${EMUPERF} /usr/bin/${DOLPHIN_CORE} ${CMD} ${POCKETUI_DOLPHIN_STATE:+-s \"${POCKETUI_DOLPHIN_STATE}\"} -e \"${1}\""), "{ours}");
            assert!(ours.contains("echo \"Launching /usr/bin/${DOLPHIN_CORE} ${CMD} -e ${1}\""), "the echo line stays as it is");
            assert_eq!(ours.replace(DIRECT, STOCK), script, "nothing else of ROCKNIX's script changes");
        }
    }

    #[test]
    fn another_script_is_left_as_it_is() {
        assert_eq!(direct("/usr/bin/dolphin-emu-nogui -e \"$1\"\n"), None, "a line we don't know");
        assert_eq!(direct(&format!("{GC_TAIL}{GC_TAIL}")), None, "two of them: not sure which one runs");
        assert_eq!(direct("eval '${EMUPERF} /usr/bin/${DOLPHIN_CORE} ${CMD} -e \"${1}\"'\n"), None, "inside an eval: a second parse would split the path");
        assert_eq!(direct("  ${EMUPERF} /usr/bin/${DOLPHIN_CORE} ${CMD} -e \"${1}\" --extra\n"), None, "more on the line than ROCKNIX's");
        let d = TestDir::new("dolphin-launch-other");
        let (script, copy) = (d.join("start_dolphin_gc.sh"), d.join("copy.sh"));
        std::fs::write(&script, "/usr/bin/dolphin-emu-nogui -e \"$1\"\n").unwrap();
        assert!(prepare_at(&script, &copy).is_err());
        assert!(prepare_at(&d.join("missing.sh"), &copy).is_err(), "no ROCKNIX script");
        assert!(!copy.exists(), "no copy written for a start that doesn't use it");
    }

    /// The changed line as bash runs it (runemu.sh starts the scripts with bash): Dolphin gets `-s <state>` as two
    /// arguments for any file name the shelf can have, and without the variable exactly ROCKNIX's arguments.
    #[test]
    fn dolphin_gets_the_state_whatever_its_name() {
        if !Path::new("/bin/bash").exists() {
            return;
        }
        // Dolphin replaced by printf: one argument per line.
        let line = DIRECT.replace("/usr/bin/${DOLPHIN_CORE}", "printf '%s\\n'");
        let run = |state: Option<&str>| {
            let mut c = Command::new("/bin/bash");
            c.args(["-c", &format!("CMD=\"-p wayland -a HLE\"; {line}"), "bash", "/storage/roms/gamecube/Beach Spikers (Europe) (En,Fr).ciso"]);
            c.env_remove(STATE_ENV);
            if let Some(s) = state {
                c.env(STATE_ENV, s);
            }
            let out = c.output().unwrap();
            assert!(out.status.success(), "{out:?}");
            String::from_utf8(out.stdout).unwrap()
        };
        let state = "/storage/roms/savestates/gamecube/Mario Kart - Double Dash!! (USA) [it's $HOME].nkit.iso.pocket-auto";
        assert_eq!(run(Some(state)), format!("-p\nwayland\n-a\nHLE\n-s\n{state}\n-e\n/storage/roms/gamecube/Beach Spikers (Europe) (En,Fr).ciso\n"));
        assert_eq!(run(None), "-p\nwayland\n-a\nHLE\n-e\n/storage/roms/gamecube/Beach Spikers (Europe) (En,Fr).ciso\n", "no state: ROCKNIX's arguments");
        assert_eq!(run(Some("")), run(None), "an empty name: ROCKNIX's arguments, never `-s \"\"`");
    }

    #[test]
    fn each_system_binds_its_own_script_and_nothing_else() {
        assert_eq!(script_for("gamecube"), Some(GC_SCRIPT));
        assert_eq!(script_for("wii"), Some(WII_SCRIPT));
        assert_eq!(script_for("ps2"), None);
        assert_eq!(target_of(copy_for(GC_SCRIPT).as_os_str()), Some(GC_SCRIPT));
        assert_eq!(target_of(copy_for(WII_SCRIPT).as_os_str()), Some(WII_SCRIPT));
        assert_eq!(target_of(OsStr::new("/run/pocket-ui/runemu.sh")), None, "only Dolphin's scripts are ever covered");
        assert_eq!(target_of(OsStr::new("/tmp/start_dolphin_gc.sh")), None, "only a copy of ours");
    }

    /// `bind_before_exec` reads the name from the command (unbridged), takes it out of the game's environment and keeps
    /// the state's name; a copy that can't be bound still starts the game.
    #[test]
    fn the_copy_name_leaves_the_game_environment_and_the_state_stays() {
        let mut cmd = Command::new("/bin/sh");
        cmd.args(["-c", r#"echo "${POCKETUI_DOLPHIN_SCRIPT-unset} ${POCKETUI_DOLPHIN_STATE-unset}""#])
            .env(BIND_ENV, "/nonexistent/start_dolphin_gc.sh")
            .env(STATE_ENV, "/s/x.pocket-auto");
        bind_before_exec(&mut cmd);
        let out = cmd.output().unwrap();
        assert!(out.status.success(), "{out:?}");
        assert_eq!(String::from_utf8_lossy(&out.stdout), "unset /s/x.pocket-auto\n");
        let mut plain = Command::new("/bin/true");
        bind_before_exec(&mut plain);
        assert!(plain.status().unwrap().success(), "without a name: nothing happens");
    }

    /// The bridge copies the environment of the command it wraps (`pad::bridge::wrap`): both names reach it, and
    /// runemu.sh gets the game as before.
    #[test]
    fn prepare_names_copy_and_state_for_the_bridge() {
        let d = TestDir::new("dolphin-launch-prep");
        let (script, copy) = (d.join("start_dolphin_gc.sh"), d.join("run/start_dolphin_gc.sh"));
        std::fs::write(&script, GC_TAIL).unwrap();
        prepare_at(&script, &copy).unwrap();
        assert!(std::fs::read_to_string(&copy).unwrap().contains(DIRECT));
        let state = Path::new("/storage/roms/savestates/gamecube/Beach Spikers.ciso.pocket-auto");
        let mut runemu = Command::new("/usr/bin/runemu.sh");
        runemu.arg("/storage/roms/gamecube/Beach Spikers.ciso").arg("-Pgamecube").env(BIND_ENV, &copy).env(STATE_ENV, state);
        let wrapped = crate::pad::bridge::wrap(&runemu).unwrap();
        assert!(wrapped.get_envs().any(|(k, v)| k == OsStr::new(BIND_ENV) && v == Some(copy.as_os_str())));
        assert!(wrapped.get_envs().any(|(k, v)| k == OsStr::new(STATE_ENV) && v == Some(state.as_os_str())));
        let args: Vec<_> = wrapped.get_args().collect();
        assert_eq!(args[1..], [OsStr::new("/usr/bin/runemu.sh"), OsStr::new("/storage/roms/gamecube/Beach Spikers.ciso"), OsStr::new("-Pgamecube")]);
    }
}
