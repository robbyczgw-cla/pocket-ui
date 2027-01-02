//! The system calls Android 8 (minSdk 26) has but its C library has no function for: bionic wraps `syncfs` from API 28
//! and `memfd_create` from API 30. A library that references a function the device's libc lacks does not load at all, so
//! these two go to the kernel directly, on Linux as well. Apps may make both from Android 8 on, and the answers are those
//! of the libc functions: -1 and errno, ENOSYS from a kernel without the call. `scripts/android/check_symbols.py` holds
//! every library of an APK to this.

use std::ffi::{c_int, c_uint, CStr};

/// `syncfs(2)`: 0 once everything written to the file system of `fd` is on it, else -1.
pub(crate) fn syncfs(fd: c_int) -> c_int {
    // SAFETY: the call takes a plain number; the kernel answers EBADF for one that is no open descriptor.
    unsafe { libc::syscall(libc::SYS_syncfs, fd) as c_int }
}

/// `memfd_create(2)`: the new descriptor, which is the caller's to close, else -1.
#[cfg_attr(all(target_os = "android", not(feature = "handheld")), allow(dead_code))] // Android's player has no showcase
pub(crate) fn memfd_create(name: &CStr, flags: c_uint) -> c_int {
    // SAFETY: the name is NUL-terminated and only read during the call.
    unsafe { libc::syscall(libc::SYS_memfd_create, name.as_ptr(), flags) as c_int }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};

    /// A save counts as on the card only when `syncfs` says so: a refusal must reach the caller, with its reason.
    #[test]
    fn a_sync_that_fails_says_so() {
        let dir = std::fs::File::open(std::env::temp_dir()).unwrap();
        assert_eq!(syncfs(dir.as_raw_fd()), 0);
        assert_eq!(syncfs(-1), -1);
        assert_eq!(std::io::Error::last_os_error().raw_os_error(), Some(libc::EBADF));
    }

    #[test]
    fn a_memory_file_is_made_and_a_refusal_is_minus_one() {
        let fd = memfd_create(c"test", libc::MFD_CLOEXEC);
        assert!(fd >= 0, "{}", std::io::Error::last_os_error());
        // SAFETY: the descriptor is new and ours.
        drop(unsafe { OwnedFd::from_raw_fd(fd) });
        assert_eq!(memfd_create(c"test", !0), -1);
        assert_eq!(std::io::Error::last_os_error().raw_os_error(), Some(libc::EINVAL));
    }
}
