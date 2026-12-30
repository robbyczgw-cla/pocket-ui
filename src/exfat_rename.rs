//! Fallback helpers for `RENAME_NOREPLACE` and `RENAME_EXCHANGE` on filesystems that do not
//! implement them (such as Linux 4.9 exFAT/FAT32 or Android FUSE).
//!
//! Callers still take the kernel fast path (`renameat2` / `hard_link`) wherever it is supported.
//! Only when the filesystem reports an unsupported error (`EINVAL`, `ENOSYS`, `EOPNOTSUPP`,
//! `ENOTSUP`, `EPERM`, or `ErrorKind::Unsupported` wrapping one of those) do we fall back:
//! - [`rename_no_replace_fallback`]: checks source presence and target absence with
//!   `symlink_metadata` (never creating a 0-byte placeholder at the target), renames directly,
//!   and best-effort syncs the parent directories without failing after a successful publish.
//! - [`rename_no_replace_at_fallback`]: the same contract on a pinned directory descriptor.
//! - [`try_rename_exchange`] / [`is_unsupported`]: shared `RENAME_EXCHANGE` probe for callers
//!   with their own journaled fallback (such as `backup_saves::psp`).

use std::fs;
use std::io;
use std::path::Path;

#[cfg(test)]
#[derive(Clone, Copy)]
enum ForcedRenameErr {
    Errno(i32),
    /// Exact error shape `fsutil::rename_no_replace` produces on Linux 4.9 exFAT when
    /// `renameat2(RENAME_NOREPLACE)` returns `EINVAL` and `hard_link` returns `EPERM`.
    UnsupportedWrapping(i32),
}

#[cfg(test)]
thread_local! {
    static FORCE_RENAME_ERR: std::cell::Cell<Option<ForcedRenameErr>> = const { std::cell::Cell::new(None) };
}

fn is_unsupported_errno(code: Option<i32>) -> bool {
    let Some(e) = code else { return false };
    e == libc::EINVAL
        || e == libc::ENOSYS
        || e == libc::EOPNOTSUPP
        || e == libc::ENOTSUP
        || e == libc::EPERM
}

/// True when `err` indicates that the kernel or filesystem lacks `RENAME_NOREPLACE`,
/// `RENAME_EXCHANGE`, or hard links.
pub(crate) fn is_unsupported(err: &io::Error) -> bool {
    if is_unsupported_errno(err.raw_os_error()) {
        return true;
    }
    if err.kind() == io::ErrorKind::Unsupported {
        return match err.get_ref().and_then(|e| e.downcast_ref::<io::Error>()) {
            Some(inner) => is_unsupported_errno(inner.raw_os_error()),
            None => true,
        };
    }
    false
}

fn parent_dir(path: &Path) -> Option<&Path> {
    path.parent().filter(|d| !d.as_os_str().is_empty())
}

fn sync_parent_dirs_best_effort(a: &Path, b: &Path) {
    if let Some(dir) = parent_dir(b) {
        crate::fsutil::sync_dir(dir);
    }
    if let Some(dir) = parent_dir(a) {
        if parent_dir(b) != Some(dir) {
            crate::fsutil::sync_dir(dir);
        }
    }
}

fn try_fsutil_rename_no_replace(from: &Path, to: &Path) -> io::Result<()> {
    #[cfg(test)]
    if let Some(forced) = FORCE_RENAME_ERR.get() {
        return Err(match forced {
            ForcedRenameErr::Errno(e) => io::Error::from_raw_os_error(e),
            ForcedRenameErr::UnsupportedWrapping(e) => {
                io::Error::new(io::ErrorKind::Unsupported, io::Error::from_raw_os_error(e))
            }
        });
    }
    crate::fsutil::rename_no_replace(from, to)
}

/// Renames `from` to `to` without replacing an existing file.
///
/// Uses `fsutil::rename_no_replace` first; if the filesystem reports that `RENAME_NOREPLACE` and
/// hard links are unsupported, verifies source presence and target absence via `symlink_metadata`,
/// performs `fs::rename`, and best-effort syncs parent directories.
pub(crate) fn rename_no_replace_fallback(from: &Path, to: &Path) -> io::Result<()> {
    match try_fsutil_rename_no_replace(from, to) {
        Ok(()) => return Ok(()),
        Err(e) if is_unsupported(&e) => {}
        Err(e) => return Err(e),
    }

    let _ = fs::symlink_metadata(from)?;

    match fs::symlink_metadata(to) {
        Ok(_) => return Err(io::Error::from(io::ErrorKind::AlreadyExists)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }

    fs::rename(from, to)?;
    sync_parent_dirs_best_effort(from, to);
    Ok(())
}

/// Pinned-directory equivalent of [`rename_no_replace_fallback`] operating on single-component
/// names within `dir_fd`.
#[allow(dead_code)]
pub(crate) fn rename_no_replace_at_fallback(dir_fd: libc::c_int, from: &str, to: &str) -> io::Result<()> {
    use std::ffi::CString;

    let a = CString::new(from.as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;
    let b = CString::new(to.as_bytes()).map_err(|_| io::Error::from(io::ErrorKind::InvalidInput))?;

    let fast = || -> io::Result<()> {
        #[cfg(test)]
        if let Some(forced) = FORCE_RENAME_ERR.get() {
            return Err(match forced {
                ForcedRenameErr::Errno(e) => io::Error::from_raw_os_error(e),
                ForcedRenameErr::UnsupportedWrapping(e) => {
                    io::Error::new(io::ErrorKind::Unsupported, io::Error::from_raw_os_error(e))
                }
            });
        }
        #[cfg(any(target_os = "linux", target_os = "android"))]
        {
            const RENAME_NOREPLACE: libc::c_uint = 1;
            // SAFETY: valid dir_fd and NUL-terminated single-component names outliving the call.
            if unsafe { libc::syscall(libc::SYS_renameat2, dir_fd, a.as_ptr(), dir_fd, b.as_ptr(), RENAME_NOREPLACE) } == 0 {
                return Ok(());
            }
            let e = io::Error::last_os_error();
            if !is_unsupported(&e) {
                return Err(e);
            }
        }
        // SAFETY: valid dir_fd and NUL-terminated names.
        if unsafe { libc::linkat(dir_fd, a.as_ptr(), dir_fd, b.as_ptr(), 0) } == 0 {
            // SAFETY: valid dir_fd and NUL-terminated name.
            unsafe { libc::unlinkat(dir_fd, a.as_ptr(), 0) };
            return Ok(());
        }
        Err(io::Error::last_os_error())
    };

    match fast() {
        Ok(()) => return Ok(()),
        Err(e) if is_unsupported(&e) => {}
        Err(e) => return Err(e),
    }

    let fstatat = |name: &CString| -> io::Result<libc::stat> {
        // SAFETY: `st` is initialized by `fstatat` before reading.
        let mut st: libc::stat = unsafe { std::mem::zeroed() };
        // SAFETY: valid dir_fd and NUL-terminated name.
        if unsafe { libc::fstatat(dir_fd, name.as_ptr(), &mut st, libc::AT_SYMLINK_NOFOLLOW) } != 0 {
            return Err(io::Error::last_os_error());
        }
        Ok(st)
    };

    let _ = fstatat(&a)?;

    match fstatat(&b) {
        Ok(_) => return Err(io::Error::from(io::ErrorKind::AlreadyExists)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => {}
        Err(e) => return Err(e),
    }

    // SAFETY: valid dir_fd and NUL-terminated names.
    if unsafe { libc::renameat(dir_fd, a.as_ptr(), dir_fd, b.as_ptr()) } != 0 {
        return Err(io::Error::last_os_error());
    }

    // Once `renameat` succeeded the entry is published; sync the directory best-effort only.
    // SAFETY: valid dir_fd.
    let _ = unsafe { libc::fsync(dir_fd) };
    Ok(())
}

/// Attempts an atomic `renameat2(RENAME_EXCHANGE)` of `a` and `b`.
#[allow(dead_code)]
pub(crate) fn try_rename_exchange(a: &Path, b: &Path) -> io::Result<()> {
    #[cfg(any(target_os = "linux", target_os = "android"))]
    {
        use std::os::unix::ffi::OsStrExt;
        const RENAME_EXCHANGE: libc::c_uint = 2;
        let a_c = std::ffi::CString::new(a.as_os_str().as_bytes())?;
        let b_c = std::ffi::CString::new(b.as_os_str().as_bytes())?;
        // SAFETY: both are NUL-terminated paths that outlive the call; the kernel only reads them.
        if unsafe {
            libc::syscall(
                libc::SYS_renameat2,
                libc::AT_FDCWD,
                a_c.as_ptr(),
                libc::AT_FDCWD,
                b_c.as_ptr(),
                RENAME_EXCHANGE,
            )
        } != 0
        {
            return Err(io::Error::last_os_error());
        }
        Ok(())
    }
    #[cfg(not(any(target_os = "linux", target_os = "android")))]
    {
        let _ = (a, b);
        Err(io::Error::from_raw_os_error(libc::ENOSYS))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::AsRawFd;

    struct ResetGuards;

    impl Drop for ResetGuards {
        fn drop(&mut self) {
            FORCE_RENAME_ERR.set(None);
            crate::fsutil::dir_syncs_fail(false);
        }
    }

    #[test]
    fn rename_no_replace_fallback_works_under_simulated_einval_and_eperm() {
        let _guard = ResetGuards;
        let cases = [
            ForcedRenameErr::Errno(libc::EINVAL),
            ForcedRenameErr::Errno(libc::EPERM),
            ForcedRenameErr::Errno(libc::ENOSYS),
            ForcedRenameErr::Errno(libc::ENOTSUP),
            ForcedRenameErr::UnsupportedWrapping(libc::EPERM),
        ];

        for forced in cases {
            FORCE_RENAME_ERR.set(Some(forced));
            let dir = tempfile::tempdir().unwrap();

            // 1. Target absent -> succeeds and moves bytes cleanly.
            let src = dir.path().join("staged.tmp");
            let dst = dir.path().join("save.srm");
            fs::write(&src, b"fresh-save").unwrap();
            rename_no_replace_fallback(&src, &dst).unwrap();
            assert!(!src.exists());
            assert_eq!(fs::read(&dst).unwrap(), b"fresh-save");

            // 2. Target already exists -> AlreadyExists, both files untouched.
            let src2 = dir.path().join("staged2.tmp");
            fs::write(&src2, b"second-save").unwrap();
            let err = rename_no_replace_fallback(&src2, &dst).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(fs::read(&src2).unwrap(), b"second-save");
            assert_eq!(fs::read(&dst).unwrap(), b"fresh-save");

            // 3. Target is a dangling symlink -> AlreadyExists, never overwritten.
            let link = dir.path().join("link.srm");
            std::os::unix::fs::symlink(dir.path().join("missing-target"), &link).unwrap();
            let err = rename_no_replace_fallback(&src2, &link).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
            assert!(fs::symlink_metadata(&link).unwrap().file_type().is_symlink());
            assert_eq!(fs::read(&src2).unwrap(), b"second-save");

            // 4. Missing source -> NotFound and nothing created at target.
            let missing_src = dir.path().join("missing.tmp");
            let untouched_dst = dir.path().join("untouched.srm");
            let err = rename_no_replace_fallback(&missing_src, &untouched_dst).unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::NotFound);
            assert!(fs::symlink_metadata(&untouched_dst).is_err());
        }
    }

    #[test]
    fn rename_no_replace_fallback_does_not_fail_after_publish_when_dir_sync_fails() {
        let _guard = ResetGuards;
        FORCE_RENAME_ERR.set(Some(ForcedRenameErr::Errno(libc::EINVAL)));
        crate::fsutil::dir_syncs_fail(true);
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("part");
        let dst = dir.path().join("staged");
        fs::write(&src, b"update-image").unwrap();
        rename_no_replace_fallback(&src, &dst).unwrap();
        assert!(!src.exists());
        assert_eq!(fs::read(&dst).unwrap(), b"update-image");
    }

    #[test]
    fn rename_no_replace_fallback_propagates_real_io_errors() {
        let _guard = ResetGuards;
        FORCE_RENAME_ERR.set(Some(ForcedRenameErr::Errno(libc::EIO)));
        let dir = tempfile::tempdir().unwrap();
        let src = dir.path().join("src");
        let dst = dir.path().join("dst");
        fs::write(&src, b"data").unwrap();
        let err = rename_no_replace_fallback(&src, &dst).unwrap_err();
        assert_eq!(err.raw_os_error(), Some(libc::EIO));
        assert!(src.exists());
        assert!(!dst.exists());
    }

    #[test]
    fn rename_no_replace_at_fallback_works_under_simulated_einval_and_eperm() {
        let _guard = ResetGuards;
        for forced in [ForcedRenameErr::Errno(libc::EINVAL), ForcedRenameErr::Errno(libc::EPERM)] {
            FORCE_RENAME_ERR.set(Some(forced));
            let dir = tempfile::tempdir().unwrap();
            let dir_file = fs::File::open(dir.path()).unwrap();
            let fd = dir_file.as_raw_fd();

            fs::write(dir.path().join("playlist.tmp"), b"Disc 1.chd\nDisc 2.chd\n").unwrap();
            rename_no_replace_at_fallback(fd, "playlist.tmp", "Game.m3u").unwrap();
            assert!(!dir.path().join("playlist.tmp").exists());
            assert_eq!(fs::read(dir.path().join("Game.m3u")).unwrap(), b"Disc 1.chd\nDisc 2.chd\n");

            fs::write(dir.path().join("playlist2.tmp"), b"other\n").unwrap();
            let err = rename_no_replace_at_fallback(fd, "playlist2.tmp", "Game.m3u").unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::AlreadyExists);
            assert_eq!(fs::read(dir.path().join("playlist2.tmp")).unwrap(), b"other\n");
            assert_eq!(fs::read(dir.path().join("Game.m3u")).unwrap(), b"Disc 1.chd\nDisc 2.chd\n");

            let err = rename_no_replace_at_fallback(fd, "missing.tmp", "unused.m3u").unwrap_err();
            assert_eq!(err.kind(), io::ErrorKind::NotFound);
            assert!(fs::symlink_metadata(dir.path().join("unused.m3u")).is_err());
        }
    }
}
