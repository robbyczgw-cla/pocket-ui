//! Home screen (Settings → Home screen): pocket-ui mini at power on and after every game, Allium staying the base (its
//! daemon starts the games, keeps the play time, its menu in the game, its list one press away).
//!
//! * **On:** Allium's launcher (`.allium/bin/allium-launcher`) is copied beside itself as `allium-launcher.allium`
//!   (checked byte for byte before anything else is touched), then the wrapper (`pak/home/allium-launcher.sh`) is put in
//!   its place through a temporary file, so the launcher's name never points at half a file. alliumd starts the wrapper
//!   whenever no game runs; it starts pocket-ui mini through the app's own `launch.sh`.
//! * **Off:** the kept launcher goes back in its place under its own name; nothing of ours is left in `.allium`. An
//!   Allium update that brings its own launcher switches the home screen off by itself (Settings then says Allium).
//!   Neither way touches a file before both are read and known: a launcher that cannot be read, is empty, damaged or
//!   cut off is an error, never "Allium's own", so the kept launcher is not lost to a card that failed for a moment
//!   or to an Allium update that stopped halfway.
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

/// A launcher's bytes. Tests make one read fail, as a card does for a moment.
fn read(path: &Path) -> std::io::Result<Vec<u8>> {
    #[cfg(test)]
    if tests::read_fails(path) {
        return Err(std::io::Error::from_raw_os_error(libc::EIO));
    }
    std::fs::read(path)
}

fn has_mark(bytes: &[u8]) -> bool {
    bytes.windows(crate::launch::WRAPPER_MARK.len()).any(|w| w == crate::launch::WRAPPER_MARK.as_bytes())
}

/// Whose launcher these bytes are: `Ok(true)` our wrapper, `Ok(false)` a program or script of Allium's. Err: neither
/// for sure (empty, the start of our wrapper cut off, or no whole program or script the system could start).
fn is_ours(bytes: &[u8]) -> Result<bool, &'static str> {
    if bytes.is_empty() {
        return Err("it is empty");
    }
    if has_mark(bytes) {
        return Ok(true);
    }
    if !(whole_program(bytes) || whole_script(bytes)) || WRAPPER.as_bytes().starts_with(bytes) {
        return Err("it is damaged");
    }
    Ok(false)
}

/// A whole ELF program, 32 or 64 bit: its header makes sense, and the program headers, the section headers (when it
/// has them, they are the end of the file) and everything it loads lie inside the file. A file cut off anywhere fails.
fn whole_program(b: &[u8]) -> bool {
    elf_fits(b).unwrap_or(false)
}

/// `whole_program`'s checks. None: a field or a table lies outside the file.
fn elf_fits(b: &[u8]) -> Option<bool> {
    if !b.starts_with(b"\x7fELF") {
        return Some(false);
    }
    let wide = match b.get(4)? {
        1 => false,
        2 => true,
        _ => return Some(false),
    };
    let big = match b.get(5)? {
        1 => false,
        2 => true,
        _ => return Some(false),
    };
    // A number of `n` bytes at `at`, in the file's byte order.
    let num = |at: usize, n: usize| -> Option<u64> {
        let field = b.get(at..at.checked_add(n)?)?;
        let push = |v: u64, x: &u8| v << 8 | u64::from(*x);
        Some(if big { field.iter().fold(0, push) } else { field.iter().rev().fold(0, push) })
    };
    // An offset or a size: 4 bytes in a 32 bit file, 8 in a 64 bit one.
    let word = |at: usize| num(at, if wide { 8 } else { 4 });
    let inside = |at: u64, len: u64| at.checked_add(len).is_some_and(|end| end <= b.len() as u64);

    let (header, ph_size, sh_size) = if wide { (64, 56, 64) } else { (52, 32, 40) };
    if b.len() < header {
        return None;
    }
    let version = b[6] == 1 && num(20, 4)? == 1;
    // A program, or one the system may load anywhere (a library has the same type).
    let kind = matches!(num(16, 2)?, 2 | 3);
    let (ph_at, sh_at) = if wide { (word(32)?, word(40)?) } else { (word(28)?, word(32)?) };
    let counts = if wide { 54 } else { 42 };
    let (ph_each, ph_count) = (num(counts, 2)?, num(counts + 2, 2)?);
    let (sh_each, sh_count) = (num(counts + 4, 2)?, num(counts + 6, 2)?);
    if !version || !kind || ph_each != ph_size || ph_count == 0 || ph_at < header as u64 || !inside(ph_at, ph_count * ph_size) {
        return Some(false);
    }
    let sections = if sh_at == 0 {
        sh_count == 0
    } else {
        // No count means that it stands in the first section header.
        sh_each == sh_size && inside(sh_at, sh_count.max(1) * sh_size)
    };
    if !sections {
        return Some(false);
    }
    let mut loads = false;
    for i in 0..ph_count {
        let ph = usize::try_from(ph_at + i * ph_size).ok()?;
        if num(ph, 4)? != 1 {
            continue; // Not PT_LOAD.
        }
        let (at, len) = if wide { (word(ph + 8)?, word(ph + 32)?) } else { (word(ph + 4)?, word(ph + 16)?) };
        if !inside(at, len) {
            return Some(false);
        }
        loads = true;
    }
    Some(loads)
}

/// A whole script: text without zero bytes, a first line that names its interpreter by its full path, and at least
/// one line after it that does something.
fn whole_script(b: &[u8]) -> bool {
    let Some(text) = std::str::from_utf8(b).ok().and_then(|t| t.strip_prefix("#!")) else { return false };
    let Some((first, body)) = text.split_once('\n') else { return false };
    let interpreter = first.split_ascii_whitespace().next().unwrap_or_default();
    !text.contains('\0')
        && interpreter.len() > 1
        && interpreter.starts_with('/')
        && !interpreter.ends_with('/')
        && body.lines().map(str::trim).any(|l| !l.is_empty() && !l.starts_with('#'))
}

fn is_wrapper(path: &Path) -> bool {
    read(path).is_ok_and(|b| has_mark(&b))
}

/// The launcher in Allium's place: its bytes and whether they are our wrapper.
fn placed(l: &Path) -> Result<(Vec<u8>, bool), String> {
    let bytes = read(l).map_err(|e| format!("Allium's launcher: {e}"))?;
    let ours = is_ours(&bytes).map_err(|e| format!("Allium's launcher: {e}"))?;
    Ok((bytes, ours))
}

/// Allium's own launcher as it was kept, checked to be one. Err: it is not there, not readable or not Allium's.
fn kept_launcher(k: &Path) -> Result<Vec<u8>, String> {
    let bytes = read(k).map_err(|e| format!("Allium's own launcher was not kept: {e}"))?;
    match is_ours(&bytes) {
        Ok(false) => Ok(bytes),
        Ok(true) => Err("the kept launcher is not Allium's".into()),
        Err(e) => Err(format!("the kept launcher is not Allium's: {e}")),
    }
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
    let (placed, ours) = placed(&l)?;
    let own = if ours {
        kept_launcher(&k)?
    } else {
        // Allium's own (the first time, or brought back by an Allium update): kept first, and checked.
        put(&k, &placed).map_err(|e| format!("could not keep Allium's launcher: {e}"))?;
        if read(&k).ok().as_deref() != Some(&placed[..]) {
            let _ = std::fs::remove_file(&k);
            return Err("the copy of Allium's launcher differs".into());
        }
        placed
    };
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
    let (_, ours) = placed(&l)?;
    if !ours {
        // Allium's own is in place already (an Allium update brought it): a stale copy goes.
        let _ = std::fs::remove_file(&k);
        return Ok(());
    }
    let kept = kept_launcher(&k)?;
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
    use std::cell::RefCell;
    use std::process::Command;

    thread_local! {
        static READ_FAILS: RefCell<Option<PathBuf>> = const { RefCell::new(None) };
    }

    /// Whether this read of `path` fails: the next one of the path set in `READ_FAILS`, once.
    pub(super) fn read_fails(path: &Path) -> bool {
        READ_FAILS.with_borrow_mut(|f| f.take_if(|p| p.as_path() == path).is_some())
    }

    fn fail_next_read(path: &Path) {
        READ_FAILS.set(Some(path.to_path_buf()));
    }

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

    /// The card fails one read of the launcher just as the home screen is switched off: an error, both files as they
    /// were, and the next try gives Allium its launcher back.
    #[test]
    fn a_failed_read_while_switching_never_costs_allium_s_launcher() {
        let d = dir("read-fails");
        let (base, _) = card(&d);
        let (l, k) = launcher(&base);
        let own = std::fs::read(&l).unwrap();
        let files = || (std::fs::read(&l).ok(), std::fs::read(&k).ok());

        // On: the launcher cannot be read, so nothing is kept or replaced.
        fail_next_read(&l);
        assert!(switch_on(&base).unwrap_err().contains("os error 5"));
        assert_eq!(files(), (Some(own.clone()), None));
        switch_on(&base).unwrap();
        let on = files();
        assert_eq!(on, (Some(WRAPPER.into()), Some(own.clone())));

        // Off: either file unreadable for a moment.
        for f in [&l, &k] {
            assert!(is_on(&base));
            fail_next_read(f);
            let e = switch_off(&base).expect_err("the failed read is told");
            assert!(e.contains("os error 5"), "{e}");
            assert_eq!(files(), on, "both files as they were");
        }
        // On again over our own wrapper, the kept launcher unreadable: nothing changes either.
        fail_next_read(&k);
        assert!(switch_on(&base).is_err());
        assert_eq!(files(), on);

        switch_off(&base).unwrap();
        assert_eq!(files(), (Some(own), None));
        for shell in shells() {
            assert_eq!(alliumd_starts(&d, &base, shell, 0), ["allium"], "{shell}");
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A launcher or a kept copy that is empty, cut off, zeroed or our own wrapper is an error both ways, and neither
    /// file is touched. Only a whole launcher of Allium's own clears the old copy.
    #[test]
    fn a_damaged_launcher_is_never_taken_for_allium_s_own() {
        let d = dir("damaged");
        let (base, _) = card(&d);
        let (l, k) = launcher(&base);
        let own = std::fs::read(&l).unwrap();
        let bad: [&[u8]; 3] = [b"", &WRAPPER.as_bytes()[..14], &[0; 64]];
        for b in bad {
            std::fs::write(&l, b).unwrap();
            std::fs::write(&k, &own).unwrap();
            assert!(switch_on(&base).is_err() && switch_off(&base).is_err(), "{b:?} in the launcher's place");
            assert_eq!((std::fs::read(&l).unwrap(), std::fs::read(&k).unwrap()), (b.to_vec(), own.clone()));
        }
        for b in bad.into_iter().chain([WRAPPER.as_bytes()]) {
            std::fs::write(&l, WRAPPER).unwrap();
            std::fs::write(&k, b).unwrap();
            assert!(switch_on(&base).is_err() && switch_off(&base).is_err(), "{b:?} kept");
            assert_eq!((std::fs::read(&l).unwrap(), std::fs::read(&k).unwrap()), (WRAPPER.into(), b.to_vec()));
        }
        // An Allium update brought its launcher back: it stays, the old copy goes.
        let update = elf(false, false);
        std::fs::write(&l, &update).unwrap();
        std::fs::write(&k, &own).unwrap();
        switch_off(&base).unwrap();
        assert_eq!((std::fs::read(&l).unwrap(), k.exists()), (update, false));
        std::fs::remove_dir_all(&d).unwrap();
    }

    /// A small whole ELF program (32 bit little endian is the Miyoo's kind): header, one PT_LOAD header, the 16 bytes
    /// it loads, and one section header at the end, as a linker lays them out.
    fn elf(wide: bool, big: bool) -> Vec<u8> {
        let (header, ph, sh): (u64, u64, u64) = if wide { (64, 56, 64) } else { (52, 32, 40) };
        let num = |v: u64, n: usize| if big { v.to_be_bytes()[8 - n..].to_vec() } else { v.to_le_bytes()[..n].to_vec() };
        let word = |v: u64| num(v, if wide { 8 } else { 4 });
        let code = header + ph;
        let mut b = b"\x7fELF".to_vec();
        b.extend([1 + wide as u8, 1 + big as u8, 1]);
        b.resize(16, 0);
        b.extend([num(2, 2), num(if wide { 183 } else { 40 }, 2), num(1, 4)].concat());
        b.extend([word(0x10000 + code), word(header), word(code + 16), num(0, 4)].concat());
        b.extend([header, ph, 1, sh, 1, 0].map(|v| num(v, 2)).concat());
        assert_eq!(b.len() as u64, header);
        b.extend(num(1, 4));
        if wide {
            b.extend(num(5, 4));
        }
        b.extend([word(code), word(0x10000 + code), word(0x10000 + code), word(16), word(16)].concat());
        if !wide {
            b.extend(num(5, 4));
        }
        b.extend(word(0x1000));
        assert_eq!(b.len() as u64, code);
        b.extend([0xAA; 16]);
        b.resize(b.len() + sh as usize, 0);
        b
    }

    /// `bytes` as an Allium update left them in the launcher's place, with the launcher kept from before: both
    /// switches refuse, and both files stay as they are, byte for byte.
    fn refused_and_the_kept_launcher_stays(name: &str, updates: &[(&str, Vec<u8>)]) {
        let d = dir(name);
        let (base, _) = card(&d);
        let (l, k) = launcher(&base);
        let own = std::fs::read(&l).unwrap();
        for (what, bytes) in updates {
            for (way, switch) in [("off", switch_off as fn(&Path) -> Result<(), String>), ("on", switch_on)] {
                std::fs::write(&l, bytes).unwrap();
                std::fs::write(&k, &own).unwrap();
                let r = switch(&base);
                let kept = std::fs::read(&k).ok();
                assert!(kept.as_ref() == Some(&own), "{what}, switched {way} ({r:?}): the kept launcher is now {kept:?}");
                assert!(std::fs::read(&l).unwrap() == *bytes, "{what}, switched {way}: the launcher's place changed");
                assert!(r.as_ref().is_err_and(|e| e.contains("it is damaged")), "{what}, switched {way}: {r:?}");
            }
        }
        std::fs::remove_dir_all(&d).unwrap();
    }

    #[test]
    fn a_cut_off_program_never_replaces_the_kept_launcher() {
        let whole = elf(false, false);
        // Fields of the 32 bit file: byte order at 5, type at 16, the program header's p_type at 52, p_filesz at 68.
        let with = |at: usize, v: u8| {
            let mut b = whole.clone();
            b[at] = v;
            b
        };
        refused_and_the_kept_launcher_stays(
            "cut-program",
            &[
                ("only the first four bytes", b"\x7fELF".to_vec()),
                ("text after the first four bytes", b"\x7fELF Allium's next launcher".to_vec()),
                ("cut in the header", whole[..51].to_vec()),
                ("cut after the header", whole[..52].to_vec()),
                ("cut in what it loads", whole[..90].to_vec()),
                ("cut in the section headers", whole[..whole.len() - 1].to_vec()),
                ("loads more than the file has", with(69, 1)),
                ("zeroed after the header", [&whole[..52], &vec![0; whole.len() - 52][..]].concat()),
                ("no byte order", with(5, 0)),
                ("an object file", with(16, 1)),
                ("loads nothing", with(52, 6)),
            ],
        );
    }

    #[test]
    fn a_cut_off_script_never_replaces_the_kept_launcher() {
        let s = |t: &str| t.as_bytes().to_vec();
        refused_and_the_kept_launcher_stays(
            "cut-script",
            &[
                ("only the first two bytes", s("#!")),
                ("no interpreter", s("#!\necho allium\n")),
                ("an interpreter without its path", s("#!sh\necho allium\n")),
                ("cut in the first line", s("#!/bin/s")),
                ("nothing after the first line", s("#!/bin/sh\n")),
                ("only comments and empty lines", s("#!/bin/sh\n\n# Allium\n  \n")),
                ("zeros after the start", s("#!\0\0\0\0\0\0")),
                ("zeros at the end", s("#!/bin/sh\necho allium\n\0\0\0\0")),
                ("not text", b"#!/bin/sh\necho \xff\xfe\n".to_vec()),
            ],
        );
    }

    /// Whole programs and scripts of every usual kind are Allium's own; a program cut off at any byte is not.
    #[test]
    fn whole_launchers_are_taken_for_allium_s_own() {
        for (wide, big) in [(false, false), (false, true), (true, false), (true, true)] {
            let b = elf(wide, big);
            assert_eq!(is_ours(&b), Ok(false), "wide {wide}, big {big}");
            for n in 0..b.len() {
                assert!(is_ours(&b[..n]).is_err(), "wide {wide}, big {big}: the first {n} bytes");
            }
        }
        // Without section headers, as some tools strip them.
        let mut b = elf(false, false);
        b.truncate(100);
        b[32..36].fill(0);
        b[46..50].fill(0);
        assert_eq!(is_ours(&b), Ok(false));
        // A program a real linker made: this test itself (it has the wrapper's mark in it, so only its shape is asked).
        #[cfg(target_os = "linux")]
        assert!(whole_program(&std::fs::read(std::env::current_exe().unwrap()).unwrap()));
        for s in ["#!/bin/sh\nexec ./launcher", "#! /bin/sh -e\n# Allium\n\nexec ./launcher\n", "#!/usr/bin/env bash\necho 'Größe'\n"] {
            assert_eq!(is_ours(s.as_bytes()), Ok(false), "{s}");
        }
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
