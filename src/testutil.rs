//! Helpers shared by the unit tests.

use std::ops::Deref;
use std::path::Path;
#[path = "../tests/common/executable.rs"]
mod executable;

/// A scratch folder for one test: it exists as long as the `TestDir` does and is removed, with everything in it, when
/// it is dropped, also when the test panics. Use it instead of `std::env::temp_dir().join(..)` + `create_dir_all`, which
/// left a folder in /tmp on every run (tens of thousands on a build machine).
///
/// It derefs to [`Path`]: `&dir` goes where a `&Path` is wanted, `dir.join("x")` works. For an owned `PathBuf` (a
/// field, a call that takes one) use `dir.to_path_buf()`. The unique name is `pocketui-<label>-XXXXXX`; the label only
/// tells a leftover (after a kill or abort) which test it came from. Never `keep()` it.
pub(crate) struct TestDir(tempfile::TempDir);

impl TestDir {
    pub(crate) fn new(label: &str) -> TestDir {
        let dir = tempfile::Builder::new().prefix(&format!("pocketui-{label}-")).tempdir().expect("a scratch folder in the temp dir");
        TestDir(dir)
    }
}

impl Drop for TestDir {
    fn drop(&mut self) {
        // Background writers of the code under test (the gamelist cache) make their folder again when they are late.
        crate::gamelist::join_writers();
    }
}

impl Deref for TestDir {
    type Target = Path;
    fn deref(&self) -> &Path {
        self.0.path()
    }
}

impl From<&TestDir> for std::path::PathBuf {
    fn from(dir: &TestDir) -> std::path::PathBuf {
        dir.0.path().to_path_buf()
    }
}

impl AsRef<Path> for TestDir {
    fn as_ref(&self) -> &Path {
        self.0.path()
    }
}

/// Writes `contents` to `path` as an executable (mode 0755), for fake programs (`curl`, `bluetoothctl`, ROCKNIX's
/// scripts ...) that the code under test then runs. Use it instead of `std::fs::write` + `set_permissions`.
///
/// Why: Linux refuses to exec a file that is open for writing anywhere (ETXTBSY, "Text file busy"). The tests run
/// on many threads, and many of them start processes. If one thread forks while another holds the script's write
/// descriptor, the forked child gets a copy of that descriptor and keeps it until it execs (close-on-exec only
/// takes effect there), so for that moment *any* exec of the script fails, even though our own thread closed the
/// file long ago. Under load the moment gets long enough to hit now and then (tests failing with "Text file busy",
/// or code that treats a failed start as "off" quietly doing nothing). Retrying the exec only papers over it.
///
/// So the file is written by a child process (`sh`, contents on its stdin): no descriptor that can write to the
/// script ever exists in this process, so no fork of ours can carry one, and once the child has exited no one
/// holds the file open. The pipe to the child is close-on-exec and isn't the script, so it can't cause the error.
/// Changed contents are published by atomic rename; a previous worker may still be running the old file.
pub(crate) fn write_executable(path: &Path, contents: impl AsRef<[u8]>) {
    executable::publish(path, contents).unwrap_or_else(|e| panic!("writing {}: {e}", path.display()));
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::process::Command;
    use std::os::unix::fs::PermissionsExt;

    #[test]
    fn writes_a_program_that_runs_and_replaces_an_older_one() {
        let dir = TestDir::new("testutil");
        let prog = dir.join("prog");
        write_executable(&prog, "#!/bin/sh\necho first\n");
        write_executable(&prog, format!("#!/bin/sh\necho {}\n", "second"));
        assert_eq!(std::fs::metadata(&prog).unwrap().permissions().mode() & 0o7777, 0o755);
        let out = Command::new(&prog).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&out.stdout), "second\n");
    }

    #[test]
    fn a_test_dir_is_unique_exists_and_goes_with_its_contents_also_when_the_test_panics() {
        let (a, b) = (TestDir::new("same"), TestDir::new("same"));
        assert_ne!(a.to_path_buf(), b.to_path_buf());
        assert!(a.is_dir() && a.file_name().unwrap().to_string_lossy().starts_with("pocketui-same-"));
        std::fs::create_dir_all(a.join("deep/er")).unwrap();
        std::fs::write(a.join("deep/er/file"), b"x").unwrap();
        let gone = a.to_path_buf();
        drop(a);
        assert!(!gone.exists(), "removed with what was in it");
        // The folder of a test that panics goes too: the value unwinds with the closure.
        let seen = std::sync::Mutex::new(None);
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            let dir = TestDir::new("panics");
            std::fs::write(dir.join("file"), b"x").unwrap();
            *seen.lock().unwrap() = Some(dir.to_path_buf());
            panic!("the test fails");
        }));
        assert!(result.is_err());
        let path = seen.lock().unwrap().take().unwrap();
        assert!(!path.exists(), "removed although the test panicked");
    }
}

/// The crate's folder as cargo says it when the test runs. `env!("CARGO_MANIFEST_DIR")` is fixed at compile time, so a
/// test binary reused from a shared build folder would read the files of a copy that is gone.
pub(crate) fn manifest_dir() -> std::path::PathBuf {
    std::path::PathBuf::from(std::env::var_os("CARGO_MANIFEST_DIR").unwrap_or_else(|| env!("CARGO_MANIFEST_DIR").into()))
}

#[path = "test_clock.rs"]
pub(crate) mod clock;
pub(crate) use clock::timeout;

/// A small HTTP/1.1 server on 127.0.0.1 for one test: each request's path (with its query) is answered from a table,
/// anything else with a 404, and every request's head (the request line and its headers) is kept, so a test can see what
/// was sent where. Stops when dropped.
pub(crate) struct HttpMock {
    /// `http://127.0.0.1:<port>`.
    pub(crate) url: String,
    heads: std::sync::Arc<std::sync::Mutex<Vec<String>>>,
    stop: std::sync::Arc<std::sync::atomic::AtomicBool>,
    thread: Option<std::thread::JoinHandle<()>>,
}

/// One answer of an [`HttpMock`]: a status, a `Location` (for a redirect) and a body.
#[derive(Clone, Debug)]
pub(crate) struct Reply {
    pub(crate) status: u16,
    pub(crate) location: Option<String>,
    pub(crate) body: Vec<u8>,
}

impl Reply {
    pub(crate) fn ok(body: Vec<u8>) -> Reply {
        Reply { status: 200, location: None, body }
    }
    pub(crate) fn status(status: u16) -> Reply {
        Reply { status, location: None, body: br#"{"detail":"error"}"#.to_vec() }
    }
    pub(crate) fn redirect(to: &str) -> Reply {
        Reply { status: 302, location: Some(to.to_string()), body: Vec::new() }
    }
}

impl HttpMock {
    pub(crate) fn new(routes: Vec<(String, Reply)>) -> HttpMock {
        use std::io::{Read, Write};
        use std::sync::atomic::Ordering;
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let heads = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let stop = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
        let (kept, st) = (heads.clone(), stop.clone());
        let thread = std::thread::spawn(move || {
            for conn in listener.incoming() {
                if st.load(Ordering::Acquire) {
                    break;
                }
                let Ok(mut c) = conn else { continue };
                let _ = c.set_read_timeout(Some(std::time::Duration::from_secs(5)));
                let mut head = Vec::new();
                let mut byte = [0u8; 1];
                while !head.ends_with(b"\r\n\r\n") && head.len() < 64 << 10 && c.read(&mut byte).unwrap_or(0) == 1 {
                    head.push(byte[0]);
                }
                let head = String::from_utf8_lossy(&head).into_owned();
                let path = head.lines().next().unwrap_or_default().split(' ').nth(1).unwrap_or_default().to_string();
                kept.lock().unwrap().push(head);
                let reply = routes.iter().find(|(p, _)| *p == path).map(|(_, r)| r.clone()).unwrap_or_else(|| Reply::status(404));
                let location = reply.location.map(|l| format!("Location: {l}\r\n")).unwrap_or_default();
                let _ = write!(c, "HTTP/1.1 {} X\r\n{location}Content-Length: {}\r\nConnection: close\r\n\r\n", reply.status, reply.body.len());
                let _ = c.write_all(&reply.body);
                let _ = c.flush();
            }
        });
        HttpMock { url, heads, stop, thread: Some(thread) }
    }

    /// The heads of the requests for paths that start with `prefix`, in order.
    pub(crate) fn heads(&self, prefix: &str) -> Vec<String> {
        self.heads.lock().unwrap().iter().filter(|h| h.lines().next().and_then(|l| l.split(' ').nth(1)).is_some_and(|p| p.starts_with(prefix))).cloned().collect()
    }

    /// Every request it had.
    pub(crate) fn asked(&self) -> usize {
        self.heads.lock().unwrap().len()
    }
}

impl Drop for HttpMock {
    fn drop(&mut self) {
        self.stop.store(true, std::sync::atomic::Ordering::Release);
        let _ = std::net::TcpStream::connect(self.url.trim_start_matches("http://"));
        if let Some(t) = self.thread.take() {
            let _ = t.join();
        }
    }
}

/// Whether a request head carries a login of any kind: an `Authorization` header or a cookie.
pub(crate) fn has_credentials(head: &str) -> bool {
    head.lines().any(|l| {
        let l = l.to_ascii_lowercase();
        l.starts_with("authorization:") || l.starts_with("cookie:")
    })
}

/// A real PNG of `w` x `h` in one colour.
pub(crate) fn png_of(w: u32, h: u32, rgb: [u8; 3]) -> Vec<u8> {
    let mut out = Vec::new();
    {
        let mut enc = png::Encoder::new(&mut out, w, h);
        enc.set_color(png::ColorType::Rgb);
        enc.set_depth(png::BitDepth::Eight);
        let px: Vec<u8> = (0..w * h).flat_map(|_| rgb).collect();
        enc.write_header().unwrap().write_image_data(&px).unwrap();
    }
    out
}

/// The token a test pairing keeps ([`romm_paired`]).
pub(crate) const ROMM_TOKEN: &str = "rmm_test_token_0123456789abcdef";

/// A data folder paired with the RomM at `server` (account, [`ROMM_TOKEN`], a list of `games`), with Settings → Games →
/// RomM → Box art from RomM first as `first`.
pub(crate) fn romm_paired(data: &Path, server: &str, games: Vec<crate::romm::Entry>, first: bool) {
    let account = crate::romm::Account { server: server.to_string(), user: "player".into(), ..Default::default() };
    crate::romm::save_account(data, &account, ROMM_TOKEN).unwrap();
    crate::romm::save_catalog(data, &crate::romm::Catalog { server: server.to_string(), fetched: 1, games, ..Default::default() }).unwrap();
    crate::romm_shelf::Prefs { romm_first: first, ..Default::default() }.save(data).unwrap();
}

/// A RomM list entry of one file: `cover` is its path on the server, `cover_url` an address elsewhere.
pub(crate) fn romm_entry(id: u64, system: &str, file: &str, cover: Option<&str>, cover_url: Option<&str>) -> crate::romm::Entry {
    crate::romm::Entry {
        id,
        system: system.into(),
        file: file.into(),
        name: file.rsplit_once('.').map_or(file, |(s, _)| s).into(),
        size: 6,
        parts: Vec::new(),
        launch: None,
        cover: cover.map(str::to_string),
        cover_url: cover_url.map(str::to_string),
        summary: None,
    }
}
