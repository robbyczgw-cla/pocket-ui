//! Home screen (Settings → Home screen): pocket-ui mini at power on and after every game, Allium staying the base (its
//! daemon starts the games, keeps the play time, its menu in the game, its list one press away).
//!
//! * **On:** Allium's launcher (`.allium/bin/allium-launcher`) is copied beside itself as `allium-launcher.allium`
//!   (checked byte for byte before anything else is touched), then the wrapper (`pak/home/allium-launcher.sh`) is put in
//!   its place through a temporary file, so the launcher's name never points at half a file. alliumd starts the wrapper
//!   whenever no game runs; it starts pocket-ui mini through the app's own `launch.sh`.
//! * **Off:** the kept launcher goes back in its place under its own name; nothing of ours is left in `.allium`. An
//!   Allium update that brings its own launcher switches the home screen off by itself (Settings then says Allium).
//! * **Never stuck:** the wrapper starts Allium's own launcher when pocket-ui mini asks for Allium's list (MENU on Home,
//!   or MENU held while it starts: a note in /tmp used once, [`ask_for_allium`]), when it did not come up twice in a
//!   row, when the app or its program is gone, or when the card has `pocket-mini-off.txt` in its top folder (from any
//!   computer). /tmp is in memory: a restart tries pocket-ui mini again.
//!
//! The app itself stays a plain Allium app (`Apps/pocket-ui mini.pak`): unpacking the zip never touches Allium.

use std::io::Write;
use std::path::{Path, PathBuf};

/// The wrapper, as it is written into Allium's launcher's place.
pub const WRAPPER: &str = include_str!("../pak/home/allium-launcher.sh");

/// The note that asks the wrapper for Allium's list once (`$POCKET_MINI_TMP`, else /tmp, as the wrapper reads it).
pub fn note_path() -> PathBuf {
    std::env::var_os("POCKET_MINI_TMP").map(PathBuf::from).unwrap_or_else(|| PathBuf::from("/tmp")).join("pocket-mini-to-allium")
}

/// Allium's launcher and the copy kept of it.
pub fn launcher(allium_base: &Path) -> (PathBuf, PathBuf) {
    let bin = allium_base.join("bin");
    (bin.join("allium-launcher"), bin.join("allium-launcher.allium"))
}

fn is_wrapper(path: &Path) -> bool {
    std::fs::read(path).is_ok_and(|b| b.windows(crate::launch::WRAPPER_MARK.len()).any(|w| w == crate::launch::WRAPPER_MARK.as_bytes()))
}

/// The home screen is pocket-ui mini: the wrapper is in the launcher's place and Allium's own is kept beside it.
pub fn is_on(allium_base: &Path) -> bool {
    let (l, k) = launcher(allium_base);
    is_wrapper(&l) && k.is_file()
}

/// Allium is on this card (its launcher is there, ours or its own): the Settings row shows.
pub fn available(allium_base: &Path) -> bool {
    launcher(allium_base).0.is_file()
}

/// Writes `bytes` to `dest` through `<dest>.pocket-mini`, synced and renamed into place (a program: rwx).
fn put(dest: &Path, bytes: &[u8]) -> std::io::Result<()> {
    put_mode(dest, bytes, 0o755)
}

/// `put` with the file's permissions.
pub fn put_mode(dest: &Path, bytes: &[u8], mode: u32) -> std::io::Result<()> {
    let mut tmp = dest.as_os_str().to_owned();
    tmp.push(".pocket-mini");
    let tmp = PathBuf::from(tmp);
    {
        let mut f = std::fs::File::create(&tmp)?;
        f.write_all(bytes)?;
        f.sync_all()?;
    }
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(mode));
    }
    std::fs::rename(&tmp, dest)?;
    sync_dir(dest);
    Ok(())
}

pub fn sync_dir(p: &Path) {
    if let Some(d) = p.parent().and_then(|d| std::fs::File::open(d).ok()) {
        let _ = d.sync_all();
    }
}

/// pocket-ui mini as the home screen. Err: nothing changed, the line says why.
pub fn switch_on(allium_base: &Path) -> Result<(), String> {
    let (l, k) = launcher(allium_base);
    let own = std::fs::read(&l).map_err(|e| format!("Allium's launcher: {e}"))?;
    if is_wrapper(&l) {
        if !k.is_file() {
            return Err("Allium's own launcher was not kept".into());
        }
    } else {
        // Allium's own (the first time, or brought back by an Allium update): kept first, and checked.
        put(&k, &own).map_err(|e| format!("could not keep Allium's launcher: {e}"))?;
        if std::fs::read(&k).ok().as_deref() != Some(&own[..]) {
            let _ = std::fs::remove_file(&k);
            return Err("the copy of Allium's launcher differs".into());
        }
    }
    put(&l, WRAPPER.as_bytes()).map_err(|e| format!("could not put the wrapper in place: {e}"))?;
    if !is_on(allium_base) {
        return Err("the wrapper did not arrive".into());
    }
    let _ = std::fs::remove_file(note_path());
    crate::log(&format!("home screen: pocket-ui mini ({} kept, {} bytes)", k.display(), own.len()));
    Ok(())
}

/// Allium's list as the home screen again: its own launcher back in its place. Err: nothing changed.
pub fn switch_off(allium_base: &Path) -> Result<(), String> {
    let (l, k) = launcher(allium_base);
    if !is_wrapper(&l) {
        // Allium's own is in place already (an Allium update brought it): a stale copy goes.
        let _ = std::fs::remove_file(&k);
        return Ok(());
    }
    let kept = std::fs::read(&k).map_err(|e| format!("Allium's own launcher was not kept: {e}"))?;
    if kept.is_empty() || is_wrapper(&k) {
        return Err("the kept launcher is not Allium's".into());
    }
    std::fs::rename(&k, &l).map_err(|e| format!("could not put Allium's launcher back: {e}"))?;
    sync_dir(&l);
    let _ = std::fs::remove_file(note_path());
    crate::log(&format!("home screen: Allium ({} back, {} bytes)", l.display(), kept.len()));
    Ok(())
}

/// The wrapper starts Allium's own list the next time alliumd starts it (once): written before pocket-ui mini ends.
pub fn ask_for_allium() {
    if let Err(e) = std::fs::write(note_path(), b"1\n") {
        crate::log(&format!("home screen: could not leave the note for Allium's list: {e}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;

    fn dir(name: &str) -> PathBuf {
        let d = std::env::temp_dir().join(format!("mini-home-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&d);
        std::fs::create_dir_all(&d).unwrap();
        d
    }

    /// A card with Allium (its launcher a script that says it ran) and the app (its program a script that ends with
    /// `code`, or writes its start's mark).
    fn card(d: &Path) -> (PathBuf, PathBuf) {
        let base = d.join("sd/.allium");
        std::fs::create_dir_all(base.join("bin")).unwrap();
        let own = "#!/bin/sh\necho allium >>\"$POCKET_MINI_TMP/ran\"\n";
        std::fs::write(base.join("bin/allium-launcher"), own).unwrap();
        let pak = d.join("sd/Apps/pocket-ui mini.pak");
        std::fs::create_dir_all(pak.join("bin")).unwrap();
        // The app's real launch.sh, its program a stand-in that says it ran and ends as told.
        std::fs::copy(concat!(env!("CARGO_MANIFEST_DIR"), "/pak/app/launch.sh"), pak.join("launch.sh")).unwrap();
        std::fs::write(pak.join("bin/pocket-mini"), "#!/bin/sh\necho mini >>\"$POCKET_MINI_TMP/ran\"\nexit \"${MINI_EXIT:-0}\"\n").unwrap();
        for f in [base.join("bin/allium-launcher"), pak.join("bin/pocket-mini")] {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        (base, pak)
    }

    /// What alliumd does whenever no game runs: start `.allium/bin/allium-launcher`, under every shell the Miyoo may
    /// have as /bin/sh. The programs that ran, in order.
    fn alliumd_starts(d: &Path, base: &Path, shell: &str, mini_exit: i32) -> Vec<String> {
        let t = d.join("tmp");
        std::fs::create_dir_all(&t).unwrap();
        let _ = std::fs::remove_file(t.join("ran"));
        let mut cmd = Command::new(shell);
        if shell.ends_with("busybox") {
            cmd.arg("sh");
        }
        let st = cmd
            .arg(base.join("bin/allium-launcher"))
            .env("ALLIUM_SD_ROOT", d.join("sd"))
            .env("POCKET_MINI_TMP", &t)
            .env("MINI_EXIT", mini_exit.to_string())
            .status()
            .unwrap();
        let _ = st;
        std::fs::read_to_string(t.join("ran")).unwrap_or_default().lines().map(str::to_string).collect()
    }

    fn shells() -> Vec<&'static str> {
        ["/bin/sh", "/bin/dash", "/bin/bash", "/usr/bin/busybox"].into_iter().filter(|s| Path::new(s).exists()).collect()
    }

    /// On and off again: Allium's launcher comes back byte for byte, and nothing of ours stays in `.allium`.
    #[test]
    fn switching_on_and_off_gives_allium_s_launcher_back_byte_for_byte() {
        let d = dir("switch");
        let (base, _) = card(&d);
        let (l, k) = launcher(&base);
        let own = std::fs::read(&l).unwrap();
        assert!(available(&base) && !is_on(&base));
        switch_on(&base).unwrap();
        assert!(is_on(&base));
        assert_eq!(std::fs::read(&k).unwrap(), own);
        assert_eq!(std::fs::read_to_string(&l).unwrap(), WRAPPER);
        // Twice is the same as once (the kept copy is never the wrapper).
        switch_on(&base).unwrap();
        assert_eq!(std::fs::read(&k).unwrap(), own);
        switch_off(&base).unwrap();
        assert!(!is_on(&base));
        assert_eq!(std::fs::read(&l).unwrap(), own);
        let left: Vec<String> = std::fs::read_dir(base.join("bin")).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        assert_eq!(left, vec!["allium-launcher".to_string()]);
        // An Allium update brought its own launcher back while on: Off tidies up, On keeps the new one.
        switch_on(&base).unwrap();
        std::fs::write(&l, "#!/bin/sh\necho allium2 >>\"$POCKET_MINI_TMP/ran\"\n").unwrap();
        assert!(!is_on(&base), "Settings says Allium");
        switch_on(&base).unwrap();
        assert!(std::fs::read_to_string(&k).unwrap().contains("allium2"));
        switch_off(&base).unwrap();
        assert!(std::fs::read_to_string(&l).unwrap().contains("allium2"));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// Without Allium's own launcher kept, the wrapper never goes away and nothing is half done.
    #[test]
    fn nothing_is_switched_without_allium_s_launcher_kept() {
        let d = dir("refuse");
        let (base, _) = card(&d);
        let (l, k) = launcher(&base);
        switch_on(&base).unwrap();
        std::fs::remove_file(&k).unwrap();
        assert!(switch_off(&base).is_err());
        assert_eq!(std::fs::read_to_string(&l).unwrap(), WRAPPER, "the wrapper stays: it still starts something");
        assert!(switch_on(&base).is_err());
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn rc5_home_recovers_the_program_before_falling_back_to_allium() {
        for shell in shells() {
            let d = dir("home-rollback");
            let (base, pak) = card(&d);
            switch_on(&base).unwrap();
            std::fs::write(pak.join("config.sh"), "POCKET_MINI_DATA=\"$ALLIUM_SD_ROOT/My Data/mini\"\n").unwrap();
            let update = d.join("sd/My Data/mini/update");
            std::fs::create_dir_all(&update).unwrap();
            std::fs::write(update.join("pending.list"), "VERSION\nbin/pocket-mini\n").unwrap();
            std::fs::write(update.join("pending.version"), "0.9.5\n").unwrap();
            std::fs::write(pak.join("VERSION.prev"), "old").unwrap();
            std::fs::write(pak.join("VERSION"), "new").unwrap();
            let bin = pak.join("bin/pocket-mini");
            let prev = pak.join("bin/pocket-mini.prev");
            std::fs::rename(&bin, &prev).unwrap();
            assert_eq!(alliumd_starts(&d, &base, shell, 0), ["mini"], "{shell}");
            assert_eq!(std::fs::read(pak.join("VERSION")).unwrap(), b"old");
            assert_eq!(std::fs::read(update.join("rolled-back")).unwrap(), b"0.9.5\n");
            assert!(!update.join("pending.version").exists());
            // A leftover backup without a pending update is not a request to restore.
            std::fs::rename(&bin, &prev).unwrap();
            assert_eq!(alliumd_starts(&d, &base, shell, 0), ["allium"], "{shell}");
            assert!(prev.is_file() && !bin.exists());
            std::fs::remove_dir_all(&d).unwrap();
        }
    }

    /// The wrapper as alliumd starts it, under each shell: pocket-ui mini at power on and after each game; Allium's
    /// own list once after MENU; Allium's list after two starts that did not come up (and pocket-ui mini again after a
    /// good start from Apps); Allium's list when the app is gone or the card's switch is there. Never nothing.
    #[test]
    fn the_wrapper_starts_pocket_ui_mini_and_falls_back_to_allium() {
        for shell in shells() {
            let d = dir(&format!("wrapper-{}", shell.rsplit('/').next().unwrap()));
            let (base, pak) = card(&d);
            switch_on(&base).unwrap();
            let t = d.join("tmp");
            std::fs::create_dir_all(&t).unwrap();
            // Power on, and after a game: pocket-ui mini (its good start clears the count, as the program does).
            assert_eq!(alliumd_starts(&d, &base, shell, 0), vec!["mini"], "{shell}: power on");
            let _ = std::fs::remove_file(t.join("pocket-mini-starts"));
            // MENU on Home: the note, then Allium's list once, then pocket-ui mini again after its game.
            std::fs::write(t.join("pocket-mini-to-allium"), "1").unwrap();
            assert_eq!(alliumd_starts(&d, &base, shell, 0), vec!["allium"], "{shell}: MENU");
            assert!(!t.join("pocket-mini-to-allium").exists(), "{shell}: the note is used once");
            assert_eq!(alliumd_starts(&d, &base, shell, 0), vec!["mini"], "{shell}: after Allium's game");
            let _ = std::fs::remove_file(t.join("pocket-mini-starts"));
            // It crashes at once (the count is left standing): twice, then Allium's list, and it stays Allium's.
            assert_eq!(alliumd_starts(&d, &base, shell, 139), vec!["mini"], "{shell}: crash 1");
            assert_eq!(alliumd_starts(&d, &base, shell, 139), vec!["mini"], "{shell}: crash 2");
            assert_eq!(alliumd_starts(&d, &base, shell, 139), vec!["allium"], "{shell}: no boot loop");
            assert_eq!(alliumd_starts(&d, &base, shell, 139), vec!["allium"], "{shell}: after Allium's game");
            // A restart (/tmp is new) tries pocket-ui mini again.
            let _ = std::fs::remove_file(t.join("pocket-mini-starts"));
            assert_eq!(alliumd_starts(&d, &base, shell, 0), vec!["mini"], "{shell}: after a restart");
            let _ = std::fs::remove_file(t.join("pocket-mini-starts"));
            // The switch from a computer, and a card whose app is gone: Allium's list.
            std::fs::write(d.join("sd/pocket-mini-off.txt"), "").unwrap();
            assert_eq!(alliumd_starts(&d, &base, shell, 0), vec!["allium"], "{shell}: pocket-mini-off.txt");
            std::fs::remove_file(d.join("sd/pocket-mini-off.txt")).unwrap();
            std::fs::remove_file(pak.join("bin/pocket-mini")).unwrap();
            assert_eq!(alliumd_starts(&d, &base, shell, 0), vec!["allium"], "{shell}: the program is gone");
            std::fs::remove_dir_all(&pak).unwrap();
            assert_eq!(alliumd_starts(&d, &base, shell, 0), vec!["allium"], "{shell}: the app is gone");
            std::fs::remove_dir_all(&d).unwrap();
        }
    }
}
