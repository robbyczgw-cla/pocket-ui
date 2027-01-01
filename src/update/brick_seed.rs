//! Seed bundled BIOS data without following card symlinks. A file that is there stays, whatever it holds: only what is
//! missing is added. `PPSSPP` has its own rule (`hostsys::psp_system`), which also updates files it can prove to be ours.
use crate::update::brick_io::{IdleIo, Pacer};
use std::ffi::{CString, OsStr, OsString};
use std::fs::File;
use std::io::{self, Read};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path};
use std::sync::atomic::{AtomicU64, Ordering};

const MARKER: &str = ".pocket-ui-data";
const PSP: &str = crate::hostsys::psp_system::FOLDER;
static TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

fn invalid() -> io::Error {
    io::Error::new(io::ErrorKind::InvalidInput, "BIOS seed path is a link or not a regular file/directory")
}
fn name(s: &OsStr) -> io::Result<CString> {
    CString::new(s.as_bytes()).map_err(|_| invalid())
}
fn sync_card() {
    // Unlike directory fsync it also works on the card's FAT.
    crate::fsutil::flush_all();
}

/// Hold every traversed directory open; openat with O_NOFOLLOW also prevents an
/// ancestor swapped to a symlink after validation from redirecting later writes.
struct Dir(File);
impl Dir {
    fn node(&self, child: &OsStr) -> io::Result<Option<File>> {
        let child = name(child)?;
        // NONBLOCK prevents a hostile FIFO/device from hanging before the type check.
        // SAFETY: valid directory descriptor and NUL-terminated single entry name.
        let fd = unsafe {
            libc::openat(
                self.0.as_raw_fd(),
                child.as_ptr(),
                libc::O_RDONLY | libc::O_CLOEXEC | libc::O_NOFOLLOW | libc::O_NONBLOCK,
            )
        };
        if fd < 0 {
            let e = io::Error::last_os_error();
            return if e.kind() == io::ErrorKind::NotFound { Ok(None) } else { Err(e) };
        }
        // SAFETY: openat returned a new owned descriptor.
        let file = unsafe { File::from_raw_fd(fd) };
        let meta = file.metadata()?;
        if !meta.is_file() && !meta.is_dir() {
            return Err(invalid());
        }
        Ok(Some(file))
    }
    fn child(&self, child: &OsStr, create: bool) -> io::Result<Option<Self>> {
        if let Some(file) = self.node(child)? {
            return if file.metadata()?.is_dir() { Ok(Some(Self(file))) } else { Err(invalid()) };
        }
        if !create {
            return Ok(None);
        }
        let child_c = name(child)?;
        // SAFETY: valid directory descriptor and single entry name. A concurrent
        // creator is accepted only if node() then opens a real, non-symlink directory.
        if unsafe { libc::mkdirat(self.0.as_raw_fd(), child_c.as_ptr(), 0o755) } != 0 {
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::AlreadyExists {
                return Err(e);
            }
        }
        self.child(child, false)?.map(Some).ok_or_else(invalid)
    }
    fn root(path: &Path, create: bool) -> io::Result<Option<Self>> {
        // Reject parent traversal even beyond a missing path component.
        if path.components().any(|c| matches!(c, Component::ParentDir | Component::Prefix(_))) {
            return Err(invalid());
        }
        let mut dir = Self(File::open(if path.is_absolute() { "/" } else { "." })?);
        for component in path.components() {
            if let Component::Normal(part) = component {
                let Some(next) = dir.child(part, create)? else {
                    return Ok(None);
                };
                dir = next;
            }
        }
        Ok(Some(dir))
    }
    fn descend(&self, parts: &[OsString], create: bool) -> io::Result<Option<Self>> {
        let mut dir = Self(self.0.try_clone()?);
        for part in parts {
            let Some(next) = dir.child(part, create)? else {
                return Ok(None);
            };
            dir = next;
        }
        Ok(Some(dir))
    }
    fn unlink(&self, child: &OsStr) -> io::Result<()> {
        let child = name(child)?;
        // SAFETY: valid directory descriptor and single entry name; no links followed.
        if unsafe { libc::unlinkat(self.0.as_raw_fd(), child.as_ptr(), 0) } == 0 {
            return Ok(());
        }
        let e = io::Error::last_os_error();
        if e.kind() == io::ErrorKind::NotFound {
            Ok(())
        } else {
            Err(e)
        }
    }
}

/// The files of `source` that `dest` lacks. A link, a folder or a file in the place of one of them is the player's: it stays,
/// with everything below it, and the others go on. A link in the source is refused.
fn collect(source: &Dir, dest: Option<&Dir>, prefix: &mut Vec<OsString>, absent: &mut Vec<Vec<OsString>>) -> io::Result<()> {
    // This proc link is to OUR held descriptor, never a card-provided link.
    let mut names = std::fs::read_dir(format!("/proc/self/fd/{}", source.0.as_raw_fd()))?
        .map(|e| e.map(|e| e.file_name()))
        .collect::<io::Result<Vec<_>>>()?;
    names.sort();
    for child in names {
        if prefix.is_empty() && child.as_os_str() == OsStr::new(MARKER) {
            return Err(invalid());
        }
        let from = source.node(&child)?.ok_or_else(invalid)?;
        if prefix.is_empty() && child.as_os_str() == OsStr::new(PSP) && from.metadata()?.is_dir() {
            continue;
        }
        let folder = from.metadata()?.is_dir();
        let target = match dest.map(|d| d.node(&child)) {
            None | Some(Ok(None)) => None,
            Some(Ok(Some(there))) if there.metadata()?.is_dir() == folder => Some(there),
            Some(Ok(Some(_))) => {
                eprintln!("brick data: {} is the player's and stays", child.to_string_lossy());
                continue;
            }
            Some(Err(e)) if is_conflict(&e) => {
                eprintln!("brick data: {} is no plain file or folder and stays", child.to_string_lossy());
                continue;
            }
            Some(Err(e)) => return Err(e),
        };
        prefix.push(child);
        if folder {
            collect(&Dir(from), target.map(Dir).as_ref(), prefix, absent)?;
        } else if target.is_none() {
            absent.push(prefix.clone());
        }
        prefix.pop();
    }
    Ok(())
}

/// A link (`O_NOFOLLOW`), or neither a file nor a folder.
fn is_conflict(e: &io::Error) -> bool {
    e.raw_os_error() == Some(libc::ELOOP) || e.kind() == io::ErrorKind::InvalidInput
}

/// A temporary belongs to its held destination directory, including on failure.
struct Temp<'a> {
    dir: &'a Dir,
    name: OsString,
    file: File,
    published: bool,
}
impl<'a> Temp<'a> {
    fn new(dir: &'a Dir, target: &OsStr) -> io::Result<Self> {
        for _ in 0..128 {
            let temp = OsString::from(format!(
                ".pocket-ui-seed-{}-{}.tmp",
                std::process::id(),
                TEMP_SEQ.fetch_add(1, Ordering::Relaxed)
            ));
            if temp.as_os_str() == target {
                continue;
            }
            let temp_c = name(&temp)?;
            // SAFETY: exclusive creation in the held directory; never open an existing link/file.
            let fd = unsafe {
                libc::openat(
                    dir.0.as_raw_fd(),
                    temp_c.as_ptr(),
                    libc::O_WRONLY | libc::O_CREAT | libc::O_EXCL | libc::O_NOFOLLOW | libc::O_CLOEXEC,
                    0o644,
                )
            };
            if fd >= 0 {
                // SAFETY: openat returned a new owned descriptor.
                return Ok(Self {
                    dir,
                    name: temp,
                    file: unsafe { File::from_raw_fd(fd) },
                    published: false,
                });
            }
            let e = io::Error::last_os_error();
            if e.kind() != io::ErrorKind::AlreadyExists {
                return Err(e);
            }
        }
        Err(io::Error::new(io::ErrorKind::AlreadyExists, "BIOS seed temporary names are occupied"))
    }
    /// Under `target` unless something has that name by now, which then stays.
    fn add(&mut self, target: &OsStr) -> io::Result<()> {
        use crate::fsutil::dirfd::{DirFd, PublishNoReplace};
        // This proc link is to OUR held descriptor.
        let dir = DirFd::open_root_allow_mount(Path::new(&format!("/proc/self/fd/{}", self.dir.0.as_raw_fd())))?;
        match dir.rename_no_replace_within(&self.name, target) {
            Ok(PublishNoReplace::Published) => self.published = true,
            Ok(PublishNoReplace::AlreadyExists | PublishNoReplace::PublishedTempLeftBehind(_)) => {}
            // A file system that can't rename without replacing: only over a name that is free right now.
            Err(e) if e.kind() == io::ErrorKind::Unsupported => {
                if self.dir.node(target)?.is_none() {
                    self.publish(target)?;
                }
            }
            Err(e) => return Err(e),
        }
        Ok(())
    }
    fn publish(&mut self, target: &OsStr) -> io::Result<()> {
        let from = name(&self.name)?;
        let to = name(target)?;
        // SAFETY: both names are in our held directory; rename replaces the leaf, follows no links. Only for the marker.
        if unsafe { libc::renameat(self.dir.0.as_raw_fd(), from.as_ptr(), self.dir.0.as_raw_fd(), to.as_ptr()) } == 0 {
            self.published = true;
            Ok(())
        } else {
            Err(io::Error::last_os_error())
        }
    }
}
impl Drop for Temp<'_> {
    fn drop(&mut self) {
        if !self.published {
            let _ = self.dir.unlink(&self.name);
        }
    }
}

pub(super) fn seed(source: &Path, dest: &Path) -> io::Result<()> {
    seed_with(source, dest, &mut |from, to| Pacer::new().copy(from, to).map(|_| ()))?;
    seed_psp(source, dest)
}

/// PPSSPP's own files. What doesn't work out is said and never stops the start: every PSP game's start goes over them again.
fn seed_psp(source: &Path, dest: &Path) -> io::Result<()> {
    use crate::hostsys::psp_system::{install, set_id, Mode};
    let source = source.join(PSP);
    if !source.is_dir() {
        return Ok(());
    }
    // Refuses a link on the way to the BIOS folder, as for every other file here.
    Dir::root(dest, true)?.ok_or_else(invalid)?;
    let _idle = IdleIo::enter()?;
    let report = install(&source, dest, &set_id(&source), Mode::Update);
    eprintln!("brick data: PPSSPP: {} new, {} updated, {} kept, {} failed", report.added, report.replaced, report.kept.len(), report.failed.len());
    Ok(())
}

/// Seed the files and publish their release only after every copy is durable.
/// The old shell's predictable `.pocket-ui-data.new` is deliberately never opened.
pub(super) fn seed_release(source: &Path, dest: &Path, release: &str) -> io::Result<()> {
    seed_release_using(source, dest, release, seed)
}

fn marker_matches(dir: &Dir, release: &str) -> io::Result<bool> {
    let Some(mut marker) = dir.node(OsStr::new(MARKER))? else {
        return Ok(false);
    };
    if !marker.metadata()?.is_file() {
        return Err(invalid());
    }
    // Bound a malformed marker, and accept the final newline written by older starters.
    if marker.metadata()?.len() > 129 {
        return Ok(false);
    }
    let mut bytes = Vec::new();
    Read::by_ref(&mut marker).take(130).read_to_end(&mut bytes)?;
    Ok(bytes == release.as_bytes() || bytes.strip_suffix(b"\n") == Some(release.as_bytes()))
}

fn seed_release_using(source: &Path, dest: &Path, release: &str, seed_files: impl FnOnce(&Path, &Path) -> io::Result<()>) -> io::Result<()> {
    if release.is_empty() || release.len() > 128 || release.contains(['\0', '\r', '\n']) {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "invalid BIOS data release"));
    }
    // Check the final marker BEFORE seed() can change any supplied data. Never
    // accept a link/directory just because all the bundled files already match.
    if let Some(dir) = Dir::root(dest, false)? {
        marker_matches(&dir, release)?;
    }
    seed_files(source, dest)?;
    let destination = Dir::root(dest, true)?.ok_or_else(invalid)?;
    if marker_matches(&destination, release)? {
        return Ok(());
    }
    let _idle = IdleIo::enter()?;
    let result = (|| {
        let mut temp = Temp::new(&destination, OsStr::new(MARKER))?;
        Pacer::new().copy(&mut release.as_bytes(), &mut temp.file)?;
        temp.file.sync_all()?;
        temp.publish(OsStr::new(MARKER))
    })();
    sync_card();
    result
}

fn seed_with(source: &Path, dest: &Path, copy: &mut dyn FnMut(&mut File, &mut File) -> io::Result<()>) -> io::Result<()> {
    let source = Dir::root(source, false)?.ok_or_else(invalid)?;
    let destination = Dir::root(dest, false)?;
    let mut absent = Vec::new();
    collect(&source, destination.as_ref(), &mut Vec::new(), &mut absent)?;
    if absent.is_empty() {
        return Ok(());
    }
    let _idle = IdleIo::enter()?;
    let destination = match destination {
        Some(d) => d,
        None => Dir::root(dest, true)?.ok_or_else(invalid)?,
    };
    if destination.node(OsStr::new(MARKER))?.is_some_and(|f| !f.metadata().is_ok_and(|m| m.is_file())) {
        return Err(invalid());
    }
    destination.unlink(OsStr::new(MARKER))?;
    sync_card(); // An interruption from here MUST make even an older RELEASE seed again.
    let result = (|| {
        for parts in absent {
            let (file_name, parents) = parts.split_last().ok_or_else(invalid)?;
            let source_dir = source.descend(parents, false)?.ok_or_else(invalid)?;
            let mut from = source_dir.node(file_name)?.ok_or_else(invalid)?;
            if !from.metadata()?.is_file() {
                return Err(invalid());
            }
            let target_dir = destination.descend(parents, true)?.ok_or_else(invalid)?;
            let mut temp = Temp::new(&target_dir, file_name)?;
            copy(&mut from, &mut temp.file)?;
            temp.file.sync_all()?;
            temp.add(file_name)?;
        }
        Ok(())
    })();
    sync_card(); // Also persist successful earlier renames on a later file's failure.
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testutil::TestDir;
    use std::io::Write;
    use std::os::unix::fs::{symlink, MetadataExt, PermissionsExt};

    fn put(path: &Path, data: &[u8]) {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, data).unwrap();
    }
    fn stamp(path: &Path) -> (u64, i64, i64) {
        let m = std::fs::metadata(path).unwrap();
        (m.ino(), m.mtime(), m.mtime_nsec())
    }
    fn no_temp(dir: &Path) -> bool {
        std::fs::read_dir(dir).unwrap().all(|e| {
            let e = e.unwrap();
            !e.file_name().as_bytes().starts_with(b".pocket-ui-seed-") && (!e.file_type().unwrap().is_dir() || no_temp(&e.path()))
        })
    }

    #[test]
    fn identical_read_only_tree_and_release_marker_are_completely_untouched() {
        let t = TestDir::new("brick-seed-unchanged");
        let source = t.join("source");
        let dest = t.join("dest");
        let data = vec![42; (256 << 10) + 17];
        put(&source.join("nested/data.bin"), &data);
        put(&dest.join("nested/data.bin"), &data);
        put(&dest.join(MARKER), b"older-release");
        let files = [dest.clone(), dest.join("nested"), dest.join("nested/data.bin"), dest.join(MARKER)];
        let before: Vec<_> = files.iter().map(|p| stamp(p)).collect();
        for p in [&dest, &dest.join("nested")] {
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o555)).unwrap();
        }
        std::fs::set_permissions(dest.join("nested/data.bin"), std::fs::Permissions::from_mode(0o444)).unwrap();
        seed_with(&source, &dest, &mut |_, _| panic!("identical data must never be copied")).unwrap();
        let after: Vec<_> = files.iter().map(|p| stamp(p)).collect();
        assert_eq!(before, after, "files and directories retain their inodes and mtimes");
        assert_eq!(std::fs::read(dest.join(MARKER)).unwrap(), b"older-release");
        assert!(no_temp(&dest));
        for p in [&dest, &dest.join("nested")] {
            std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    /// ScummVM's engine data on a used card: a theme or an ini the player changed stays, only what is missing comes.
    #[test]
    fn only_missing_files_are_added_and_the_players_stay() {
        let t = TestDir::new("brick-seed-changed");
        let source = t.join("source");
        let dest = t.join("dest");
        put(&source.join("scummvm/theme/modern.zip"), b"new theme");
        put(&source.join("scummvm/extra/sky.cpt"), b"additional data");
        put(&source.join("scummvm/extra/identical.bin"), b"keep exactly");
        put(&source.join("scummvm/extra/linked.bin"), b"ours");
        put(&source.join("scummvm/extra/folder.bin"), b"ours");
        put(&source.join("scummvm/shaders/crt.glsl"), b"ours");
        put(&dest.join("scummvm/theme/modern.zip"), b"my  theme");
        put(&dest.join("scummvm/extra/identical.bin"), b"keep exactly");
        put(&dest.join("user-owned.bin"), b"my BIOS");
        put(&dest.join(MARKER), b"old-release");
        put(&t.join("outside.bin"), b"outside");
        symlink(t.join("outside.bin"), dest.join("scummvm/extra/linked.bin")).unwrap();
        std::fs::create_dir(dest.join("scummvm/extra/folder.bin")).unwrap();
        std::fs::create_dir(t.join("outside")).unwrap();
        symlink(t.join("outside"), dest.join("scummvm/shaders")).unwrap();
        let own = ["scummvm/theme/modern.zip", "scummvm/extra/identical.bin", "user-owned.bin"];
        let before = own.map(|p| stamp(&dest.join(p)));
        seed_release(&source, &dest, "new-release").unwrap();
        assert_eq!(std::fs::read(dest.join("scummvm/extra/sky.cpt")).unwrap(), b"additional data");
        assert_eq!(std::fs::read(dest.join("scummvm/theme/modern.zip")).unwrap(), b"my  theme");
        assert_eq!(before, own.map(|p| stamp(&dest.join(p))));
        assert_eq!(std::fs::read(t.join("outside.bin")).unwrap(), b"outside");
        assert!(std::fs::read_dir(t.join("outside")).unwrap().next().is_none(), "nothing through the link");
        assert!(dest.join("scummvm/extra/folder.bin").is_dir());
        assert_eq!(std::fs::read(dest.join(MARKER)).unwrap(), b"new-release", "a conflict doesn't seed again at every start");
        assert!(no_temp(&dest));
    }

    /// PPSSPP's folder goes by its own rule, and a player's folder under a file's name doesn't stop the start.
    #[test]
    fn ppsspps_files_come_and_a_players_file_or_folder_stays() {
        let t = TestDir::new("brick-seed-psp");
        let source = t.join("source");
        let dest = t.join("dest");
        for file in ["compat.ini", "ppge_atlas.zim", "flash0/font/ltn0.pgf"] {
            put(&source.join("PPSSPP").join(file), b"ours");
        }
        put(&dest.join("PPSSPP/flash0/font/ltn0.pgf"), b"my font");
        std::fs::create_dir(dest.join("PPSSPP/compat.ini")).unwrap();
        let font = stamp(&dest.join("PPSSPP/flash0/font/ltn0.pgf"));
        seed_release(&source, &dest, "new-release").unwrap();
        assert_eq!(std::fs::read(dest.join("PPSSPP/ppge_atlas.zim")).unwrap(), b"ours");
        assert_eq!(font, stamp(&dest.join("PPSSPP/flash0/font/ltn0.pgf")));
        assert!(dest.join("PPSSPP/compat.ini").is_dir());
        assert_eq!(std::fs::read(dest.join(MARKER)).unwrap(), b"new-release");
    }

    #[test]
    fn absent_destination_is_created_but_empty_source_does_not_create_it() {
        let t = TestDir::new("brick-seed-absent");
        let source = t.join("source");
        let dest = t.join("not-yet/BIOS");
        std::fs::create_dir(&source).unwrap();
        seed(&source, &dest).unwrap();
        assert!(!dest.exists());
        put(&source.join("nested/bios.bin"), b"bios");
        seed(&source, &dest).unwrap();
        assert_eq!(std::fs::read(dest.join("nested/bios.bin")).unwrap(), b"bios");
        assert!(!dest.join(MARKER).exists());
    }

    #[test]
    fn symlinks_in_the_source_and_on_the_way_fail_before_changing_files() {
        for case in [
            "source-file",
            "source-dir",
            "source-root",
            "source-ancestor",
            "dest-root",
            "dest-ancestor",
            "marker",
        ] {
            let t = TestDir::new("brick-seed-no-links");
            let source = t.join("source");
            let dest = t.join("dest");
            put(&source.join("nested/bios.bin"), b"new");
            put(&source.join("missing.bin"), b"new");
            put(&dest.join("nested/bios.bin"), b"old");
            put(&dest.join(MARKER), b"old-release");
            let mut source_arg = source.clone();
            let mut dest_arg = dest.clone();
            match case {
                "source-file" => {
                    std::fs::rename(source.join("nested/bios.bin"), t.join("outside")).unwrap();
                    symlink(t.join("outside"), source.join("nested/bios.bin")).unwrap();
                }
                "source-dir" => {
                    std::fs::rename(source.join("nested"), t.join("outside")).unwrap();
                    symlink(t.join("outside"), source.join("nested")).unwrap();
                }
                "source-root" => {
                    symlink(&source, t.join("link")).unwrap();
                    source_arg = t.join("link");
                }
                "source-ancestor" => {
                    symlink(t.as_ref(), t.join("link")).unwrap();
                    source_arg = t.join("link/source");
                }
                "dest-root" => {
                    symlink(&dest, t.join("link")).unwrap();
                    dest_arg = t.join("link");
                }
                "dest-ancestor" => {
                    symlink(t.as_ref(), t.join("link")).unwrap();
                    dest_arg = t.join("link/dest");
                }
                "marker" => {
                    std::fs::rename(dest.join(MARKER), t.join("outside")).unwrap();
                    symlink(t.join("outside"), dest.join(MARKER)).unwrap();
                }
                _ => unreachable!(),
            }
            assert!(seed(&source_arg, &dest_arg).is_err(), "{case}");
            assert!(!dest.join("missing.bin").exists(), "{case}");
            assert_eq!(std::fs::read(dest.join("nested/bios.bin")).unwrap(), b"old", "{case}");
            assert_eq!(std::fs::read(dest.join(MARKER)).unwrap(), b"old-release", "{case}");
            assert!(no_temp(&dest));
        }
    }

    #[test]
    fn partial_failure_publishes_no_part_and_invalidates_release_for_repair() {
        let t = TestDir::new("brick-seed-interrupted");
        let source = t.join("source");
        let dest = t.join("dest");
        for file in ["a.bin", "b.bin"] {
            put(&source.join(file), b"new content");
        }
        put(&dest.join(MARKER), b"old-release");
        let mut count = 0;
        let result = seed_with(&source, &dest, &mut |from, to| {
            assert!(!dest.join(MARKER).exists(), "marker must be gone before the first write");
            count += 1;
            if count == 2 {
                to.write_all(b"partial")?;
                return Err(io::Error::other("simulated full card"));
            }
            Pacer::new().copy(from, to).map(|_| ())
        });
        assert!(result.is_err());
        assert_eq!(std::fs::read(dest.join("a.bin")).unwrap(), b"new content");
        assert!(!dest.join("b.bin").exists(), "a failed copy never shows");
        assert!(!dest.join(MARKER).exists());
        assert!(no_temp(&dest));
        seed(&source, &dest).unwrap();
        assert_eq!(std::fs::read(dest.join("b.bin")).unwrap(), b"new content");
    }

    #[test]
    fn a_marker_in_the_source_is_refused_without_writes() {
        let t = TestDir::new("brick-seed-conflict");
        let source = t.join("source");
        let dest = t.join("dest");
        put(&source.join("a.bin"), b"new");
        put(&source.join(MARKER), b"untrusted marker");
        put(&dest.join(MARKER), b"old-release");
        assert!(seed(&source, &dest).is_err());
        assert!(!dest.join("a.bin").exists());
        assert_eq!(std::fs::read(dest.join(MARKER)).unwrap(), b"old-release");
        assert!(no_temp(&dest));
    }

    #[test]
    fn release_publication_ignores_legacy_temp_symlink_and_keeps_foreign_data() {
        let t = TestDir::new("brick-seed-release-temp-link");
        let source = t.join("source");
        let dest = t.join("dest");
        put(&source.join("bios.bin"), b"new data");
        put(&dest.join(MARKER), b"old-release");
        put(&t.join("user-owned.bin"), b"never overwrite this BIOS");
        symlink(t.join("user-owned.bin"), dest.join(".pocket-ui-data.new")).unwrap();
        seed_release(&source, &dest, "new-release").unwrap();
        assert_eq!(std::fs::read(dest.join("bios.bin")).unwrap(), b"new data");
        assert_eq!(std::fs::read(dest.join(MARKER)).unwrap(), b"new-release");
        assert_eq!(std::fs::read(t.join("user-owned.bin")).unwrap(), b"never overwrite this BIOS");
        assert!(std::fs::symlink_metadata(dest.join(".pocket-ui-data.new")).unwrap().is_symlink());
        assert!(no_temp(&dest));
    }

    #[test]
    fn final_release_marker_link_or_directory_is_refused_before_data_changes() {
        for directory in [false, true] {
            let t = TestDir::new("brick-seed-release-marker-link");
            let source = t.join("source");
            let dest = t.join("dest");
            put(&source.join("bios.bin"), b"new");
            put(&dest.join("bios.bin"), b"old");
            put(&t.join("user-owned.bin"), b"user data");
            if directory {
                std::fs::create_dir(dest.join(MARKER)).unwrap();
            } else {
                symlink(t.join("user-owned.bin"), dest.join(MARKER)).unwrap();
            }
            assert!(seed_release(&source, &dest, "new-release").is_err());
            assert_eq!(std::fs::read(dest.join("bios.bin")).unwrap(), b"old");
            assert_eq!(std::fs::read(t.join("user-owned.bin")).unwrap(), b"user data");
            assert!(no_temp(&dest));
        }
    }

    #[test]
    fn same_files_and_same_release_including_legacy_newline_remain_untouched() {
        for marker in [b"release-1".as_slice(), b"release-1\n".as_slice()] {
            let t = TestDir::new("brick-seed-release-unchanged");
            let source = t.join("source");
            let dest = t.join("dest");
            put(&source.join("bios.bin"), b"same");
            put(&dest.join("bios.bin"), b"same");
            put(&dest.join(MARKER), marker);
            let before = [stamp(&dest), stamp(&dest.join("bios.bin")), stamp(&dest.join(MARKER))];
            std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o555)).unwrap();
            seed_release(&source, &dest, "release-1").unwrap();
            assert_eq!(before, [stamp(&dest), stamp(&dest.join("bios.bin")), stamp(&dest.join(MARKER))]);
            assert_eq!(std::fs::read(dest.join(MARKER)).unwrap(), marker);
            assert!(no_temp(&dest));
            std::fs::set_permissions(&dest, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
    }

    #[test]
    fn invalid_release_is_rejected_before_any_destination_mutation() {
        let t = TestDir::new("brick-seed-release-invalid");
        let source = t.join("source");
        let dest = t.join("dest");
        put(&source.join("bios.bin"), b"new");
        put(&dest.join("bios.bin"), b"old");
        put(&dest.join(MARKER), b"old-release");
        let before = [stamp(&dest), stamp(&dest.join("bios.bin")), stamp(&dest.join(MARKER))];
        for release in [
            String::new(),
            "x".repeat(129),
            "bad\0release".into(),
            "bad\rrelease".into(),
            "bad\nrelease".into(),
        ] {
            assert!(seed_release(&source, &dest, &release).is_err());
            assert_eq!(before, [stamp(&dest), stamp(&dest.join("bios.bin")), stamp(&dest.join(MARKER))]);
            assert_eq!(std::fs::read(dest.join("bios.bin")).unwrap(), b"old");
            assert_eq!(std::fs::read(dest.join(MARKER)).unwrap(), b"old-release");
            let absent = t.join("not-created");
            assert!(seed_release(&source, &absent, &release).is_err());
            assert!(!absent.exists());
        }
    }

    #[test]
    fn partial_copy_failure_never_publishes_a_new_release_marker() {
        let t = TestDir::new("brick-seed-release-partial");
        let source = t.join("source");
        let dest = t.join("dest");
        for file in ["a.bin", "b.bin"] {
            put(&source.join(file), b"new content");
        }
        put(&dest.join(MARKER), b"old-release");
        let mut count = 0;
        let result = seed_release_using(&source, &dest, "new-release", |source, dest| {
            seed_with(source, dest, &mut |from, to| {
                assert!(!dest.join(MARKER).exists());
                count += 1;
                if count == 2 {
                    to.write_all(b"partial")?;
                    return Err(io::Error::other("simulated full card"));
                }
                Pacer::new().copy(from, to).map(|_| ())
            })
        });
        assert!(result.is_err());
        assert_eq!(std::fs::read(dest.join("a.bin")).unwrap(), b"new content");
        assert!(!dest.join("b.bin").exists());
        assert!(!dest.join(MARKER).exists());
        assert!(no_temp(&dest));
    }

    #[test]
    fn unchanged_files_with_new_release_only_replace_the_marker() {
        let t = TestDir::new("brick-seed-release-only");
        let source = t.join("source");
        let dest = t.join("dest");
        put(&source.join("bios.bin"), b"same");
        put(&dest.join("bios.bin"), b"same");
        put(&dest.join(MARKER), b"old-release");
        let before = stamp(&dest.join("bios.bin"));
        seed_release(&source, &dest, &"r".repeat(128)).unwrap();
        assert_eq!(before, stamp(&dest.join("bios.bin")));
        assert_eq!(std::fs::read(dest.join(MARKER)).unwrap(), vec![b'r'; 128]);
        assert!(no_temp(&dest));
    }
}
