//! Quit with save, then nothing more: no library's exit handler runs once pocket-core has closed its window. On the RG Rotate
//! (T618) the GPU driver (libmali) ends EGL from such a handler; by then the window had closed the Wayland connection, and
//! the handler wrote into the freed display: pocket-core crashed on quitting Mario Kart DS with a save (02.12.2026, core
//! dump: exit → libmali → eglTerminate → wl_proxy_destroy). The stub core here registers a handler the same way (pinned in
//! memory, as libmali is) and notes when it runs. The window goes through EGL to the software compositor of the real-player
//! journeys (`scripts/wayland-player.py`, Mesa in software). `cargo test --test quit_exit_handlers`.
#![cfg(all(target_os = "linux", not(feature = "brick")))]

use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::process::{Child, Command};
use std::time::{Duration, Instant};

#[path = "../src/test_clock.rs"]
mod test_clock;

const STUB: &str = concat!(r#"#define _GNU_SOURCE
#define WIDTH 160
#define HEIGHT 144
#define FPS 60.0
#define RATE 48000.0
#define NO_SRAM
#define retro_deinit stub_default_deinit
#define retro_serialize_size stub_default_size
#define retro_serialize stub_default_serialize
#define retro_unserialize stub_default_unserialize

"#, include_str!("../scripts/crash-sweep/stub-core.c"), r#"
#undef retro_deinit
#undef retro_serialize_size
#undef retro_serialize
#undef retro_unserialize
#include <dlfcn.h>
#include <fcntl.h>
#include <stdlib.h>
#include <unistd.h>
static void touch(const char *env) {
    const char *path = getenv(env);
    if (path) close(open(path, O_CREAT | O_WRONLY, 0644));
}
size_t retro_serialize_size(void) { return 16; }
bool retro_serialize(void *d, size_t s) { memset(d, 7, s); return true; }
bool retro_unserialize(const void *d, size_t s) { (void)d; (void)s; return true; }
void retro_deinit(void) { touch("STUB_DEINIT_MARK"); }
/* As a GPU driver: stays loaded until the process ends, and cleans up from an exit handler then. */
static void late(void) { touch("STUB_EXIT_MARK"); }
__attribute__((constructor)) static void pin(void) {
    Dl_info self;
    if (dladdr((void *)pin, &self)) dlopen(self.dli_fname, RTLD_NOW | RTLD_NODELETE | RTLD_NOLOAD);
    atexit(late);
}
"#);

struct Kill(Child);

impl Drop for Kill {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn wait_for(what: &str, limit: Duration, mut ok: impl FnMut() -> bool) {
    let end = Instant::now() + test_clock::timeout(limit);
    while !ok() {
        assert!(Instant::now() < end, "no {what} after {limit:?}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

#[test]
fn quit_with_save_ends_without_library_exit_handlers() {
    let dir = tempfile::Builder::new().prefix("pocketui-quit-exit-").tempdir().unwrap();
    let p = dir.path();
    std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700)).unwrap();
    std::fs::write(p.join("stub.c"), STUB).unwrap();
    let core = p.join("stub_libretro.so");
    let built = Command::new("cc").args(["-shared", "-fPIC", "-o"]).arg(&core).arg(p.join("stub.c")).args(["-lm", "-ldl"]).output()
        .expect("the test builds a stub core and needs a C compiler (cc)");
    assert!(built.status.success(), "cc: {}", String::from_utf8_lossy(&built.stderr));
    // The sound goes to a file through the journeys' PulseAudio stand-in, never to the host's sound server.
    let sink = Command::new("cc").args(["-shared", "-fPIC", "-O1", "-o"]).arg(p.join("libpulse-simple.so.0"))
        .arg(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/audio_sink.c")).arg("-lm").output().unwrap();
    assert!(sink.status.success(), "cc: {}", String::from_utf8_lossy(&sink.stderr));
    std::fs::create_dir_all(p.join("roms/gb")).unwrap();
    let rom = p.join("roms/gb/Quit Test.gb");
    std::fs::write(&rom, [0u8; 32]).unwrap();
    std::fs::create_dir_all(p.join("data")).unwrap();

    let socket = p.join("wayland-test");
    let display_log = p.join("compositor.log");
    let log = std::fs::File::create(&display_log).unwrap();
    let mut compositor = Kill(Command::new("python3")
        .args(["-I", concat!(env!("CARGO_MANIFEST_DIR"), "/scripts/wayland-player.py")]).arg(&socket)
        .stdout(log.try_clone().unwrap()).stderr(log).spawn().expect("python3 for the software compositor"));
    wait_for("software EGL compositor", Duration::from_secs(5), || socket.exists() || compositor.0.try_wait().unwrap().is_some());
    assert!(socket.exists(), "{}", std::fs::read_to_string(&display_log).unwrap_or_default());

    let (exit_mark, deinit_mark) = (p.join("exit-handler-ran"), p.join("deinit-ran"));
    let log_path = p.join("pocket-core.log");
    let log = std::fs::File::create(&log_path).unwrap();
    let mut player = Kill(Command::new(env!("CARGO_BIN_EXE_pocket-core"))
        .arg(&core).arg(&rom).args(["--system", "gb"])
        .env("POCKET_CORE_TEST", "1").env("POCKETUI_MOCK", "1")
        .env("POCKETUI_DATA", p.join("data")).env("POCKETUI_STATES", p.join("states")).env("TMPDIR", p)
        .env("WAYLAND_DISPLAY", &socket).env("XDG_RUNTIME_DIR", p).env_remove("DISPLAY")
        .env("LIBGL_ALWAYS_SOFTWARE", "1").env("vblank_mode", "0")
        .env("LD_LIBRARY_PATH", p).env("POCKET_CORE_AUDIO", "pulse").env("POCKET_TEST_AUDIO_OUT", p.join("audio.out"))
        .env("STUB_EXIT_MARK", &exit_mark).env("STUB_DEINIT_MARK", &deinit_mark)
        .stdout(log.try_clone().unwrap()).stderr(log).spawn().unwrap());
    let read = || std::fs::read_to_string(&log_path).unwrap_or_default();
    wait_for("first frame", Duration::from_secs(60), || {
        assert!(player.0.try_wait().unwrap().is_none(), "pocket-core ended before its first frame:\n{}", read());
        read().contains("first frame")
    });
    // The command pipe, opened without blocking: a player that died meanwhile fails the test instead of hanging it.
    let fifo = p.join("pocket-core.cmd");
    wait_for("command pipe", Duration::from_secs(10), || {
        assert!(player.0.try_wait().unwrap().is_none(), "pocket-core ended before the quit:\n{}", read());
        std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&fifo)
            .and_then(|mut f| f.write_all(b"quit\n")).is_ok()
    });
    let mut status = None;
    wait_for("end of pocket-core", Duration::from_secs(60), || {
        status = player.0.try_wait().unwrap();
        status.is_some()
    });
    let (status, log) = (status.unwrap(), read());
    assert!(p.join("states/gb/Quit Test.pstate.auto.z").exists(), "the quit saved the moment:\n{log}");
    assert!(deinit_mark.exists(), "the core was unloaded (retro_deinit) before the end:\n{log}");
    assert_eq!(status.code(), Some(0), "pocket-core ends cleanly after the quit:\n{log}");
    assert!(!exit_mark.exists(), "a library's exit handler ran after the window had closed (libmali crashed there):\n{log}");
}
