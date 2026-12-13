//! Fault-tolerant stdout/stderr to log redirection for Android processes (`:player` and `:handheld`).
//!
//! Avoids every pitfall of naive `pipe` + `dup2` + `BufRead::lines()` redirection:
//! - Spawns the reader thread via `thread::Builder::new().spawn(...)` BEFORE touching stdio FDs (no panic, clean abort).
//! - Checks every `dup2` result and rolls back `fd 1` if redirecting `fd 2` fails.
//! - Closes the original pipe write end (`pipe[1]`) right after `dup2` so EOF reaches the reader cleanly.
//! - Reads in bounded 4 KiB byte chunks, decodes with `String::from_utf8_lossy`, caps line buffers at 1024 bytes,
//!   and retries `EINTR` so binary output or overlong lines never terminate the reader or grow memory unboundedly.

use std::io::{self, Read};
use std::time::Duration;

/// Chunk size read from the pipe on each syscall.
pub const READ_CHUNK_BYTES: usize = 4096;
/// Maximum bytes buffered before flushing a line without a newline.
pub const MAX_LINE_BYTES: usize = 1024;

/// Flushes a bounded line buffer, keeping up to 3 trailing bytes of an incomplete valid UTF-8 sequence for the next chunk.
fn flush_bounded_line(line_buf: &mut Vec<u8>, emit: &mut impl FnMut(&str)) {
    if line_buf.is_empty() {
        return;
    }
    match std::str::from_utf8(line_buf) {
        Ok(valid) => {
            emit(valid);
            line_buf.clear();
        }
        Err(err) if err.error_len().is_none() && err.valid_up_to() > 0 => {
            let cut = err.valid_up_to();
            let text = String::from_utf8_lossy(&line_buf[..cut]);
            emit(&text);
            line_buf.drain(..cut);
        }
        Err(_) => {
            let text = String::from_utf8_lossy(line_buf);
            emit(&text);
            line_buf.clear();
        }
    }
}

/// Drains `reader` in bounded byte chunks, emitting lossy UTF-8 lines of at most `MAX_LINE_BYTES` bytes.
/// Invalid UTF-8 bytes, overlong lines without `\n`, and `EINTR` never abort the reader.
pub fn drain_reader<R: Read>(mut reader: R, mut emit: impl FnMut(&str)) {
    let mut chunk = [0u8; READ_CHUNK_BYTES];
    let mut line_buf: Vec<u8> = Vec::with_capacity(MAX_LINE_BYTES);
    loop {
        match reader.read(&mut chunk) {
            Ok(0) => {
                if line_buf.last() == Some(&b'\r') {
                    line_buf.pop();
                }
                if !line_buf.is_empty() {
                    let text = String::from_utf8_lossy(&line_buf);
                    emit(&text);
                    line_buf.clear();
                }
                break;
            }
            Ok(n) => {
                for &b in &chunk[..n] {
                    if b == b'\n' {
                        if line_buf.last() == Some(&b'\r') {
                            line_buf.pop();
                        }
                        let text = String::from_utf8_lossy(&line_buf);
                        emit(&text);
                        line_buf.clear();
                    } else {
                        line_buf.push(b);
                        if line_buf.len() >= MAX_LINE_BYTES {
                            flush_bounded_line(&mut line_buf, &mut emit);
                        }
                    }
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) if e.kind() == io::ErrorKind::WouldBlock => {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            }
            Err(_) => {
                if !line_buf.is_empty() {
                    let text = String::from_utf8_lossy(&line_buf);
                    emit(&text);
                    line_buf.clear();
                }
                break;
            }
        }
    }
}

#[cfg(unix)]
mod unix_redirect {
    use super::drain_reader;
    use std::io;
    use std::os::unix::io::{AsRawFd, FromRawFd, OwnedFd, RawFd};

    fn set_cloexec(fd: RawFd) {
        // SAFETY: `fd` is an open descriptor owned by this process.
        unsafe {
            let flags = libc::fcntl(fd, libc::F_GETFD);
            if flags >= 0 {
                let _ = libc::fcntl(fd, libc::F_SETFD, flags | libc::FD_CLOEXEC);
            }
        }
    }

    fn dup_backup(fd: RawFd) -> Option<OwnedFd> {
        // SAFETY: duplicates an open descriptor with `FD_CLOEXEC` (or fallback `dup` + `set_cloexec`).
        let duped = unsafe { libc::fcntl(fd, libc::F_DUPFD_CLOEXEC, 0) };
        if duped >= 0 {
            // SAFETY: `duped` is a freshly created owned fd.
            return Some(unsafe { OwnedFd::from_raw_fd(duped) });
        }
        // SAFETY: fallback `dup` on `fd`.
        let fallback = unsafe { libc::dup(fd) };
        if fallback >= 0 {
            set_cloexec(fallback);
            // SAFETY: `fallback` is a freshly created owned fd.
            return Some(unsafe { OwnedFd::from_raw_fd(fallback) });
        }
        None
    }

    fn dup2_retry(oldfd: RawFd, newfd: RawFd) -> io::Result<()> {
        if newfd < 0 {
            return Err(io::Error::from_raw_os_error(libc::EBADF));
        }
        loop {
            // SAFETY: `oldfd` is our live pipe write end; `newfd` is checked non-negative.
            let res = unsafe { libc::dup2(oldfd, newfd) };
            if res >= 0 {
                return Ok(());
            }
            let err = io::Error::last_os_error();
            if err.kind() != io::ErrorKind::Interrupted {
                return Err(err);
            }
        }
    }

    /// Redirects `fd_a` and `fd_b` to a fresh pipe drained by a named background thread calling `emit`.
    /// Returns `Some(JoinHandle)` on success and `None` on any error (with `fd_a`/`fd_b` restored and no leaked FDs).
    pub(crate) fn redirect_fds_with<F>(fd_a: RawFd, fd_b: RawFd, emit: F) -> Option<std::thread::JoinHandle<()>>
    where
        F: FnMut(&str) + Send + 'static,
    {
        let mut fds = [0 as libc::c_int; 2];
        // SAFETY: `fds` points to valid writable memory for `pipe(2)`.
        if unsafe { libc::pipe(fds.as_mut_ptr()) } != 0 {
            return None;
        }
        set_cloexec(fds[0]);
        set_cloexec(fds[1]);
        // SAFETY: both pipe ends are freshly created descriptors owned solely by us.
        let read_file = unsafe { std::fs::File::from_raw_fd(fds[0]) };
        let write_fd = unsafe { OwnedFd::from_raw_fd(fds[1]) };

        let backup_a = dup_backup(fd_a);

        // Spawn the reader thread BEFORE calling `dup2`: if spawning fails, stdio FDs remain completely untouched
        // and both pipe ends are closed cleanly when `read_file` and `write_fd` drop.
        let handle = std::thread::Builder::new()
            .name("stdio-log".into())
            .spawn(move || drain_reader(read_file, emit))
            .ok()?;

        if dup2_retry(write_fd.as_raw_fd(), fd_a).is_err() {
            // Dropping `write_fd` closes `pipe[1]` so the reader thread observes EOF and exits cleanly.
            drop(write_fd);
            drop(backup_a);
            let _ = handle.join();
            return None;
        }
        if dup2_retry(write_fd.as_raw_fd(), fd_b).is_err() {
            // Roll back `fd_a` to its original target before closing `pipe[1]`.
            if let Some(orig_a) = backup_a {
                let _ = dup2_retry(orig_a.as_raw_fd(), fd_a);
                drop(orig_a);
            }
            drop(write_fd);
            let _ = handle.join();
            return None;
        }

        // Explicitly close our original pipe write end (`pipe[1]`) and backup FD; only `fd_a` and `fd_b` remain.
        drop(backup_a);
        drop(write_fd);
        Some(handle)
    }

    /// Installs process-wide stdout/stderr redirection to `emit` at most once.
    /// Never panics; if pipe creation, thread spawn, or `dup2` fails, stdio FDs stay untouched.
    pub fn install<F>(emit: F) -> bool
    where
        F: FnMut(&str) + Send + 'static,
    {
        static INSTALLED: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
        *INSTALLED.get_or_init(|| redirect_fds_with(1, 2, emit).is_some())
    }
}

#[cfg(unix)]
pub use unix_redirect::install;

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    struct FlakyReader<'a> {
        chunks: &'a [Result<&'a [u8], io::ErrorKind>],
        idx: usize,
    }

    impl<'a> Read for FlakyReader<'a> {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            if self.idx >= self.chunks.len() {
                return Ok(0);
            }
            let item = self.chunks[self.idx];
            self.idx += 1;
            match item {
                Ok(bytes) => {
                    let n = bytes.len().min(buf.len());
                    buf[..n].copy_from_slice(&bytes[..n]);
                    Ok(n)
                }
                Err(kind) => Err(io::Error::new(kind, "injected")),
            }
        }
    }

    #[test]
    fn drain_reader_survives_invalid_utf8_binary_and_eintr() {
        let stream: &[Result<&[u8], io::ErrorKind>] = &[
            Ok(b"first line\r\n"),
            Err(io::ErrorKind::Interrupted),
            Ok(b"bin:\xff\xfe\x80\x00end\n"),
            Err(io::ErrorKind::Interrupted),
            Ok(b"after binary\nfinal no newline"),
        ];
        let mut lines = Vec::new();
        drain_reader(FlakyReader { chunks: stream, idx: 0 }, |line| lines.push(line.to_string()));
        assert_eq!(lines.len(), 4, "must continue reading past invalid UTF-8 and EINTR: {lines:?}");
        assert_eq!(lines[0], "first line");
        assert!(lines[1].starts_with("bin:") && lines[1].ends_with("end") && lines[1].contains('\u{FFFD}'));
        assert_eq!(lines[2], "after binary");
        assert_eq!(lines[3], "final no newline");
    }

    #[test]
    fn drain_reader_caps_overlong_lines_without_newline_and_preserves_utf8() {
        let mut data = vec![b'A'; MAX_LINE_BYTES * 3 + 123];
        data.extend_from_slice(b"\nafter-long\n");
        let mut lines = Vec::new();
        drain_reader(Cursor::new(data), |line| lines.push(line.to_string()));
        assert_eq!(lines.len(), 5, "3 full chunks + 123-byte remainder + after-long");
        for chunk in &lines[..3] {
            assert_eq!(chunk.len(), MAX_LINE_BYTES);
            assert!(chunk.bytes().all(|b| b == b'A'));
        }
        assert_eq!(lines[3].len(), 123);
        assert_eq!(lines[4], "after-long");

        // Multi-byte UTF-8 character straddling the 1024-byte boundary must not corrupt into replacement chars.
        let mut utf8_boundary = vec![b'x'; MAX_LINE_BYTES - 1];
        utf8_boundary.extend_from_slice("äöü\n".as_bytes());
        let mut utf8_lines = Vec::new();
        drain_reader(Cursor::new(utf8_boundary), |line| utf8_lines.push(line.to_string()));
        assert_eq!(utf8_lines.len(), 2);
        assert_eq!(utf8_lines[0].len(), MAX_LINE_BYTES - 1);
        assert_eq!(utf8_lines[1], "äöü");
    }

    #[cfg(unix)]
    #[test]
    fn redirect_fds_closes_original_write_end_and_rolls_back_on_dup2_error() {
        use std::io::Write;
        use std::os::unix::io::{AsRawFd, FromRawFd};
        use std::sync::{Arc, Mutex};

        // Allocate two sacrificial descriptors backed by temporary pipes (never touching test runner stdout/stderr).
        let make_pipe = || -> (std::fs::File, std::fs::File) {
            let mut fds = [0 as libc::c_int; 2];
            assert_eq!(unsafe { libc::pipe(fds.as_mut_ptr()) }, 0);
            unsafe { (std::fs::File::from_raw_fd(fds[0]), std::fs::File::from_raw_fd(fds[1])) }
        };

        // 1. Success path: both FDs route to reader, binary + text both arrive, and closing both redirected FDs
        // triggers immediate EOF (proving the original `pipe[1]` was closed after `dup2`).
        let (_ra, mut wa) = make_pipe();
        let (_rb, mut wb) = make_pipe();
        let collected = Arc::new(Mutex::new(Vec::<String>::new()));
        let sink = Arc::clone(&collected);
        let handle = unix_redirect::redirect_fds_with(wa.as_raw_fd(), wb.as_raw_fd(), move |line| {
            sink.lock().unwrap().push(line.to_string());
        })
        .expect("redirect on valid fds succeeds");

        wa.write_all(b"from-a\n\xff\xfe\n").unwrap();
        wb.write_all(b"from-b\n").unwrap();
        drop(wa);
        drop(wb);
        // If `pipe[1]` were leaked open, `handle.join()` would hang forever!
        handle.join().expect("reader thread exits cleanly once redirected FDs close");
        let lines = collected.lock().unwrap();
        assert!(lines.iter().any(|l| l == "from-a"), "missing line from fd_a: {lines:?}");
        assert!(lines.iter().any(|l| l.contains('\u{FFFD}')), "missing lossy binary line: {lines:?}");
        assert!(lines.iter().any(|l| l == "from-b"), "missing line from fd_b: {lines:?}");

        // 2. Failure rollback path: invalid second FD (`-1`) MUST fail cleanly and restore `fd_a` to its original target.
        let (mut orig_ra, mut orig_wa) = make_pipe();
        let failed = unix_redirect::redirect_fds_with(orig_wa.as_raw_fd(), -1, |_| {});
        assert!(failed.is_none(), "invalid second fd must fail cleanly without panic");
        orig_wa.write_all(b"still-original").unwrap();
        drop(orig_wa);
        let mut restored = String::new();
        orig_ra.read_to_string(&mut restored).unwrap();
        assert_eq!(restored, "still-original", "fd_a must be rolled back to its original descriptor on dup2 failure");
    }
}
