//! Quit with save, then nothing more: no library's exit handler runs once pocket-core has closed its window. On the RG Rotate
//! (T618) the GPU driver (libmali) ends EGL from such a handler; by then the window had closed the Wayland connection, and
//! the handler wrote into the freed display: pocket-core crashed on quitting Mario Kart DS with a save (02.12.2026, core
//! dump: exit → libmali → eglTerminate → wl_proxy_destroy). The stub core here registers a handler the same way (pinned in
//! memory, as libmali is) and notes when it runs. The window goes through EGL to the software compositor of the real-player
//! journeys (`scripts/wayland-player.py`, Mesa in software). The same quit shows when `closed` goes into pocket-ui's pipe
//! (`fast_switch::CLOSED`). `cargo test --test quit_exit_handlers`.
#![cfg(all(target_os = "linux", not(feature = "brick")))]

use std::io::{BufRead, Write};
use std::os::fd::{AsRawFd, FromRawFd};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::os::unix::process::CommandExt;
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
#include <stdio.h>
#include <stdlib.h>
#include <unistd.h>
static void touch(const char *env) {
    const char *path = getenv(env);
    if (path) close(open(path, O_CREAT | O_WRONLY, 0644));
}
size_t retro_serialize_size(void) { return 16; }
bool retro_serialize(void *d, size_t s) { memset(d, 7, s); return true; }
bool retro_unserialize(const void *d, size_t s) { (void)d; (void)s; return true; }
/* Observe the actual EGL binding on the thread flushing the core's final buffered write.
 * Use the same pipe to make the order observable even if the reader runs only after exit. */
static void *(*current)(void);
static int report;
static ssize_t flushed(void *cookie, const char *data, size_t n) {
    (void)cookie; (void)data;
    const char *line = current() ? "still-bound\n" : "flushed-unbound\n";
    write(report, line, strlen(line));
    return n;
}
void retro_deinit(void) {
    /* Simulate a slow memory card write so an early closed line arrives before the mark. */
    usleep(200000);
    touch("STUB_DEINIT_MARK");
    void *egl = dlopen("libEGL.so.1", RTLD_NOW);
    current = egl ? dlsym(egl, "eglGetCurrentContext") : NULL;
    if (!current || !current()) return;
    report = dup(atoi(getenv("POCKET_HANDOFF_FD")));
    FILE *stream = fopencookie(NULL, "w", (cookie_io_functions_t){ .write = flushed });
    if (stream) fputc('x', stream);
}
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

/// What a Quit left: the lines of the hand-over pipe, the player's status and log, and what stood when `closed` was read.
struct Quit {
    dir: tempfile::TempDir,
    lines: Vec<String>,
    status: std::process::ExitStatus,
    log: String,
    deinit_first: bool,
    receipt_first: String,
    /// When the game's moments were free for others again: whether the core had been unloaded and the Quit's receipt was there.
    free_after: Option<(bool, bool)>,
}

/// Whether somebody else could change the moments of the game at `p` now, as the launcher asks before it does.
fn free(p: &std::path::Path) -> bool {
    pocket_ui::moments::outside::lock(&p.join("data"), &p.join("states/gb/Quit Test")).unwrap().is_some()
}

/// Plays the stub core and quits it with `command`, after `prepare` had the card's folder.
fn quit_after(command: &str, prepare: impl FnOnce(&std::path::Path)) -> Quit {
    quit_twice(command, None, prepare)
}

/// As `quit_after`, for a Quit the game answers by staying: with `then` (the token of that answer, the Quit that ends it) the
/// game has to be whole after `command`, as if nobody had asked.
fn quit_twice(command: &str, then: Option<(u64, &str)>, prepare: impl FnOnce(&std::path::Path)) -> Quit {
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
    prepare(p);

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
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_pocket-core"));
    cmd.arg(&core).arg(&rom).args(["--system", "gb"])
        .env("POCKET_CORE_TEST", "1").env("POCKETUI_MOCK", "1")
        .env("POCKETUI_DATA", p.join("data")).env("POCKETUI_STATES", p.join("states")).env("TMPDIR", p)
        .env("WAYLAND_DISPLAY", &socket).env("XDG_RUNTIME_DIR", p).env_remove("DISPLAY")
        .env("LIBGL_ALWAYS_SOFTWARE", "1").env("vblank_mode", "0")
        .env("LD_LIBRARY_PATH", p).env("POCKET_CORE_AUDIO", "pulse").env("POCKET_TEST_AUDIO_OUT", p.join("audio.out"))
        .env("STUB_EXIT_MARK", &exit_mark).env("STUB_DEINIT_MARK", &deinit_mark)
        .stdout(log.try_clone().unwrap()).stderr(log);
    // The hand-over pipe, as pocket-ui gives it: only this child has the write end.
    let mut fds = [0; 2];
    // SAFETY: pipe2 writes two descriptors, owned by the files made of them here and nowhere else.
    let (from_player, write) = unsafe {
        assert_eq!(libc::pipe2(fds.as_mut_ptr(), libc::O_CLOEXEC), 0);
        (std::fs::File::from_raw_fd(fds[0]), std::fs::File::from_raw_fd(fds[1]))
    };
    let fd = write.as_raw_fd();
    cmd.env("POCKET_HANDOFF_FD", fd.to_string());
    // SAFETY: fcntl is async-signal-safe.
    unsafe { cmd.pre_exec(move || if libc::fcntl(fd, libc::F_SETFD, 0) == -1 { Err(std::io::Error::last_os_error()) } else { Ok(()) }) };
    let mut player = Kill(cmd.spawn().unwrap());
    drop(write);
    let (deinit, receipt) = (deinit_mark.clone(), p.join("pocket-core.exit"));
    let heard = std::sync::Arc::new(std::sync::Mutex::new(Vec::<String>::new()));
    let told = heard.clone();
    let lines = std::thread::spawn(move || {
        let (mut lines, mut deinit_first, mut receipt_first) = (Vec::new(), false, String::new());
        for line in std::io::BufReader::new(from_player).lines().map_while(Result::ok) {
            if line == "closed" {
                deinit_first = deinit.exists();
                receipt_first = std::fs::read_to_string(&receipt).unwrap_or_default();
            }
            told.lock().unwrap().push(line.clone());
            lines.push(line);
        }
        (lines, deinit_first, receipt_first)
    });
    let read = || std::fs::read_to_string(&log_path).unwrap_or_default();
    wait_for("first frame", Duration::from_secs(60), || {
        assert!(player.0.try_wait().unwrap().is_none(), "pocket-core ended before its first frame:\n{}", read());
        read().contains("first frame")
    });
    assert!(!free(p), "the game plays, and its moments are free for everybody:\n{}", read());
    // The command pipe, opened without blocking: a player that died meanwhile fails the test instead of hanging it.
    let fifo = p.join("pocket-core.cmd");
    let mut send = |command: &str| wait_for("command pipe", Duration::from_secs(10), || {
        assert!(player.0.try_wait().unwrap().is_none(), "pocket-core ended before {command:?}:\n{}", read());
        std::fs::OpenOptions::new().write(true).custom_flags(libc::O_NONBLOCK).open(&fifo)
            .and_then(|mut f| f.write_all(format!("{command}\n").as_bytes())).is_ok()
    });
    send(command);
    if let Some((token, end)) = then {
        wait_for("answer that the game stays", Duration::from_secs(30), || heard.lock().unwrap().contains(&format!("stays {token}")));
        // Longer than its teardown takes.
        std::thread::sleep(Duration::from_millis(1000));
        let receipt = std::fs::read_to_string(p.join("pocket-core.exit")).unwrap_or_default();
        let words: Vec<&str> = receipt.split_whitespace().collect();
        assert!(matches!(words[..], [_, "failed", _, "alive", t] if t == token.to_string()), "{receipt:?}\n{}", read());
        assert!(!deinit_mark.exists(), "the core of a game that stays was unloaded:\n{}", read());
        assert!(!free(p), "the game stays, and its moments are free for everybody:\n{}", read());
        let lines = heard.lock().unwrap().clone();
        assert!(!lines.iter().any(|l| l == "closed" || l == "saved"), "{lines:?}\n{}", read());
        send(end);
    }
    let (mut status, mut free_after) = (None, None);
    wait_for("end of pocket-core", Duration::from_secs(60), || {
        if free_after.is_none() && free(p) {
            free_after = Some((deinit_mark.exists(), std::fs::read_to_string(p.join("pocket-core.exit")).is_ok_and(|r| r.contains(" ended"))));
        }
        status = player.0.try_wait().unwrap();
        status.is_some()
    });
    let (status, log) = (status.unwrap(), read());
    let (lines, deinit_first, receipt_first) = lines.join().unwrap();
    assert!(free(p), "the game is over, and its moments stay locked:\n{log}");
    Quit { dir, lines, status, log, deinit_first, receipt_first, free_after }
}

#[test]
fn quit_with_save_ends_without_library_exit_handlers() {
    let q = quit_after("quit", |_| {});
    let (p, log) = (q.dir.path(), &q.log);
    assert!(p.join("states/gb/Quit Test.pstate.auto.z").exists(), "the quit saved the moment:\n{log}");
    assert!(p.join("deinit-ran").exists(), "the core was unloaded (retro_deinit) before the end:\n{log}");
    assert_eq!(q.status.code(), Some(0), "pocket-core ends cleanly after the quit:\n{log}");
    assert!(!p.join("exit-handler-ran").exists(), "a library's exit handler ran after the window had closed (libmali crashed there):\n{log}");
    // pocket-ui shows the shelf on this line: nothing of the game may still be to come.
    assert_eq!(q.lines.iter().filter(|l| *l == "closed").count(), 1, "{:?}\n{log}", q.lines);
    assert_eq!(q.lines.last().map(String::as_str), Some("closed"), "{:?}", q.lines);
    assert!(!q.lines.iter().any(|l| l == "saved"), "a plain quit hands nothing over: {:?}", q.lines);
    assert!(q.lines.iter().map(String::as_str).collect::<Vec<_>>().ends_with(&["flushed-unbound", "closed"]),
        "the buffered write must finish with EGL released before the shelf returns: {:?}", q.lines);
    assert!(q.deinit_first, "the core writes its own files at unload: `closed` comes after that\n{log}");
    assert!(matches!(q.free_after, None | Some((true, true))), "the moments were free before the core and the Quit were through: {:?}\n{log}", q.free_after);
    assert!(q.receipt_first.contains(" saved ") && q.receipt_first.contains(" ended"), "the receipt stands before `closed`: {:?}", q.receipt_first);
}

/// An exit save the card refused: the game stays, whole and with its moments locked, whoever asked. The end the player then
/// chooses, or the device needs, takes the core down in order and never says `closed`.
#[test]
fn a_quit_whose_save_failed_stays_until_an_end_without_it() {
    for (ask, end, answer) in [("quit save 41", "quit nosave 42", " failed discarded ended 42"), ("quit confirm 41", "quit forced 42", " ended 42")] {
        // A folder where the moment goes: putting the file in place fails, also for root.
        let q = quit_twice(ask, Some((41, end)), |p| {
            for name in ["Quit Test.pstate.auto", "Quit Test.pstate.auto.z"] {
                std::fs::create_dir_all(p.join("states/gb").join(name).join("in-the-way")).unwrap();
            }
        });
        let p = q.dir.path();
        assert!(p.join("deinit-ran").exists(), "{end}: the core was unloaded (retro_deinit) before the end:\n{}", q.log);
        assert!(!p.join("exit-handler-ran").exists(), "{end}: a library's exit handler ran after the window had closed:\n{}", q.log);
        assert_eq!(q.status.code(), Some(0), "{end}\n{}", q.log);
        let receipt = std::fs::read_to_string(p.join("pocket-core.exit")).unwrap_or_default();
        assert!(receipt.contains(" failed ") && receipt.trim_end().ends_with(answer), "{end}: {receipt:?}\n{}", q.log);
        assert!(q.lines.iter().any(|l| l == "frame") && !q.lines.iter().any(|l| l == "closed" || l == "saved"), "{end}: {:?}\n{}", q.lines, q.log);
        assert!(matches!(q.free_after, None | Some((true, true))), "{end}: the moments were free before the core was through: {:?}\n{}", q.free_after, q.log);
    }
}

/// Quit without saving the moment, and a hand-over asked of a core whose unload may write files: both are done with `closed`.
#[test]
fn every_other_quit_of_ours_says_closed_too() {
    for command in ["quit nosave", "quit handoff"] {
        let q = quit_after(command, |_| {});
        assert_eq!(q.lines.last().map(String::as_str), Some("closed"), "{command}: {:?}\n{}", q.lines, q.log);
        assert!(q.deinit_first && !q.lines.iter().any(|l| l == "saved"), "{command}: {:?}\n{}", q.lines, q.log);
        assert_eq!(q.dir.path().join("states/gb/Quit Test.pstate.auto.z").exists(), command == "quit handoff", "{command}\n{}", q.log);
    }
}

/// Somebody else is at the game's moments (a Continue from RomM is put in place): the game waits for a while, and when that
/// doesn't end it doesn't start, says why, and has touched nothing.
#[test]
fn a_game_whose_moments_are_in_use_does_not_start() {
    let dir = tempfile::Builder::new().prefix("pocketui-moments-busy-").tempdir().unwrap();
    let p = dir.path();
    std::fs::create_dir_all(p.join("roms/gb")).unwrap();
    std::fs::create_dir_all(p.join("data")).unwrap();
    std::fs::create_dir_all(p.join("states/gb")).unwrap();
    let rom = p.join("roms/gb/Quit Test.gb");
    std::fs::write(&rom, [0u8; 32]).unwrap();
    let auto = p.join("states/gb/Quit Test.pstate.auto.z");
    pocket_ui::state_file::lay_out(&auto, b"moment").unwrap();
    let before = std::fs::read(&auto).unwrap();
    // Whether the game's start came past its lock, to the core, which isn't there. Any other end says nothing about the lock.
    let start = || {
        let player = Command::new(env!("CARGO_BIN_EXE_pocket-core")).arg(p.join("none_libretro.so")).arg(&rom).args(["--system", "gb"])
            .env("POCKET_CORE_TEST", "1").env("POCKETUI_MOCK", "1").env("POCKETUI_LANG", "en")
            .env("POCKETUI_DATA", p.join("data")).env("POCKETUI_STATES", p.join("states")).env("TMPDIR", p)
            .env_remove("DISPLAY").env_remove("WAYLAND_DISPLAY").output().unwrap();
        let log = format!("{}{}", String::from_utf8_lossy(&player.stdout), String::from_utf8_lossy(&player.stderr));
        let at_core = log.lines().any(|l| l.contains("none_libretro.so") && l.contains("cannot open shared object file"));
        let refused = log.contains(pocket_ui::save_copy::SAVES_IN_USE);
        assert!(!player.status.success() && !log.contains("panicked at") && at_core != refused, "unsuitable run, it says nothing about the lock ({}):\n{log}", player.status);
        at_core
    };
    let names = || std::fs::read_dir(p.join("states/gb")).unwrap().map(|e| e.unwrap().file_name()).collect::<Vec<_>>();
    let held = pocket_ui::moments::outside::lock(&p.join("data"), &p.join("states/gb/Quit Test")).unwrap().expect("nobody plays");
    assert!(!start(), "the game started past the lock");
    // Why, for the shelf: in this run's own folder, not in a file that every run on the machine shares.
    let said = std::fs::read_to_string(p.join("pocket-core.error")).unwrap_or_default();
    assert!(said.contains(pocket_ui::save_copy::SAVES_IN_USE), "the reason isn't in the run's folder: {said:?}");
    assert_eq!(names(), ["Quit Test.pstate.auto.z"]);
    assert_eq!(std::fs::read(&auto).unwrap(), before);
    // The same start once nobody is at the moments any more.
    drop(held);
    assert!(start(), "the game doesn't start although nobody is at its moments");
}
