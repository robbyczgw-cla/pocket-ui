//! A 3D core's pictures handed to `pocket-fb --dmabuf` in GPU memory (`src/brick_dmabuf.rs`): pocket-core and pocket-fb as they ship, a
//! core that numbers its pictures (`fixtures/dmabuf_core.c`), and `fixtures/dmabuf.c` as the GPU's driver under both. A machine without
//! Mesa's software GPU fails here instead of passing with nothing checked.

use std::io::Write;
use std::os::unix::fs::{FileExt, OpenOptionsExt};
use std::path::{Path, PathBuf};
use std::process::{Child, Command};
use std::sync::OnceLock;
use std::time::{Duration, Instant};

use pocket_ui::control::ipc;

const ON: &str = "[brick-gles] dmabuf on: ";
const OFF: &str = "[brick-gles] dmabuf off, frames are read back: ";
const SCREEN: (u32, u32) = (320, 240);

/// The libraries and the core, built once.
fn built() -> &'static Path {
    static DIR: OnceLock<tempfile::TempDir> = OnceLock::new();
    DIR.get_or_init(|| {
        let dir = tempfile::tempdir().unwrap();
        let cc = |args: &[&str], out: &str| assert!(Command::new("cc").args(["-shared", "-fPIC"]).args(args).arg("-o").arg(dir.path().join(out)).status().unwrap().success(), "{out}");
        let gpu = ["-Wl,--no-as-needed", "tests/fixtures/dmabuf.c", "-lEGL", "-ldl"];
        cc(&gpu, "gpu.so");
        cc(&[&gpu[..], &["-DNO_BO"]].concat(), "old-gbm.so");
        cc(&["-Iscripts/crash-sweep", "tests/fixtures/dmabuf_core.c", "-lm"], "numbers_libretro.so");
        dir
    })
    .path()
}

/// What a game is started with.
#[derive(Default)]
struct Start<'a> {
    /// Without `--dmabuf`.
    plain_bridge: bool,
    env: &'a [(&'a str, &'a str)],
    /// Files in the driver's folder (`fixtures/dmabuf.c`): pocket-core's, pocket-fb's.
    core: &'a [(&'a str, &'a str)],
    bridge: &'a [(&'a str, &'a str)],
    old_gbm: bool,
}

struct Play {
    core: Child,
    bridge: Child,
    dir: tempfile::TempDir,
}

impl Drop for Play {
    fn drop(&mut self) {
        self.signal(&self.bridge, libc::SIGCONT);
        for child in [&mut self.core, &mut self.bridge] {
            let _ = child.kill();
            let _ = child.wait();
        }
    }
}

impl Play {
    /// A game with `POCKET_CORE_BRICK_DMABUF=1`.
    fn new(start: Start) -> Play {
        let dir = tempfile::tempdir().unwrap();
        let d = dir.path();
        for sub in ["gpu", "bridge", "stub", "tmp", "states", "data/game-settings"] {
            std::fs::create_dir_all(d.join(sub)).unwrap();
        }
        for (sub, files) in [("gpu", start.core), ("bridge", start.bridge)] {
            std::fs::write(d.join(sub).join("trace"), "").unwrap();
            for (name, text) in files {
                std::fs::write(d.join(sub).join(name), text).unwrap();
            }
        }
        std::fs::write(d.join("game.n64"), b"numbers").unwrap();
        std::fs::write(d.join("asound.conf"), "pcm.!default { type null }\n").unwrap();
        // The picture's own pixels, and no line about HOME over them.
        std::fs::write(d.join("data/game-settings/n64.json"), r#"{"scaling":"fullscreen","sharpness":"sharp","effect":"none","frame":"none"}"#).unwrap();
        std::fs::write(d.join("data/home-told"), "").unwrap();
        std::fs::write(d.join("fb"), vec![0u8; (SCREEN.0 * SCREEN.1 * 4) as usize]).unwrap();
        let mesa = |c: &mut Command, gpu: &str| {
            c.env("EGL_PLATFORM", "surfaceless").env("LIBGL_ALWAYS_SOFTWARE", "1").env("BRICK_EGL_LIB", built().join("gpu.so")).env("TEST_DMABUF", d.join(gpu));
        };
        let log = |name: &str| std::fs::File::options().create(true).append(true).open(d.join(name)).unwrap();
        let mut bridge = Command::new(env!("CARGO_BIN_EXE_pocket-fb"));
        bridge.arg("--wayland").arg(d.join("w")).arg("--ipc").arg(d.join("i")).arg("--fb").arg(d.join("fb"))
            .args(["--mode", &format!("{}x{}x32", SCREEN.0, SCREEN.1), "--gl", "--gl-window", "pbuffer"]).args((!start.plain_bridge).then_some("--dmabuf")).stderr(log("bridge.log"));
        mesa(&mut bridge, "bridge");
        let bridge = bridge.spawn().unwrap();
        until("pocket-fb's sockets", || d.join("w").exists() && d.join("i").exists());
        say(d, (160, 120), (160, 120), true);
        let mut core = Command::new(env!("CARGO_BIN_EXE_pocket-core"));
        core.arg(built().join("numbers_libretro.so")).arg(d.join("game.n64")).args(["--system", "n64"])
            .env("STUB", d.join("stub")).env("POCKET_CORE_TEST", "1").env("TMPDIR", d.join("tmp"))
            .env("POCKET_CORE_SOFTWARE", "1").env("POCKETUI_DEVICE", "brick").env("POCKETUI_BOOT_SCREENS", "0")
            .env("WAYLAND_DISPLAY", d.join("w")).env("SWAYSOCK", d.join("i")).env("XDG_RUNTIME_DIR", d)
            .env("POCKETUI_DATA", d.join("data")).env("POCKETUI_STATES", d.join("states")).env("ALSA_CONFIG_PATH", d.join("asound.conf"))
            .env("POCKET_CORE_BRICK_DIRECT", "0").env("POCKET_CORE_BRICK_WINDOW", "gbm-pbuffer").env("BRICK_DRM_RENDER", "/dev/null")
            .env("BRICK_GBM_LIB", built().join(if start.old_gbm { "old-gbm.so" } else { "gpu.so" })).env("POCKET_CORE_BRICK_DMABUF", "1")
            .env_remove("POCKET_CORE_BRICK_READBACK").env_remove("POCKET_CORE_BRICK_TIMING").env_remove("POCKET_CORE_BRICK_GPU_BEHIND")
            .envs(start.env.iter().copied()).stdout(log("core.out")).stderr(log("core.log"));
        mesa(&mut core, "gpu");
        let core = core.spawn().unwrap();
        let play = Play { core, bridge, dir };
        play.until("the first pictures", || play.drawn() > 3 || play.log().contains("GL context"));
        assert!(!play.log().contains("GL context"), "this test needs Mesa's software GPU: {}", play.log());
        play
    }

    /// The same with its pictures on the GPU.
    fn on(start: Start) -> Play {
        let play = Play::new(start);
        play.until("the pictures on the GPU", || play.log().contains(ON) || play.log().contains(OFF));
        assert!(play.log().contains(ON), "{}", play.log());
        // Read for the last time before the line in the log.
        let from = play.drawn();
        play.until("a picture that way", || play.drawn() > from + 2);
        play
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.path().join(name)
    }

    fn text(&self, name: &str) -> String {
        std::fs::read_to_string(self.path(name)).unwrap_or_default()
    }

    /// pocket-core's errors, where the lines about the pictures are.
    fn log(&self) -> String {
        self.text("core.log")
    }

    fn until(&self, what: &str, mut ok: impl FnMut() -> bool) {
        let start = Instant::now();
        while !ok() {
            assert!(start.elapsed() < Duration::from_secs(30), "no {what} after 30 s\n{}\n{}\n{}", self.log(), self.text("core.out"), self.text("bridge.log"));
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// The number of the last picture the core drew.
    fn drawn(&self) -> u32 {
        std::fs::read(self.path("stub/at")).ok().and_then(|b| b.try_into().ok()).map_or(0, u32::from_le_bytes)
    }

    /// The picture on the screen, by its number; None while it isn't whole, upright and in its own colours.
    fn on_screen(&self) -> Option<u32> {
        let fb = std::fs::read(self.path("fb")).unwrap();
        number(SCREEN, |x, y| {
            let at = ((y * SCREEN.0 + x) * 4) as usize;
            fb.get(at..at + 3).map_or([0; 3], |p| [p[2], p[1], p[0]])
        })
    }

    /// Pictures drawn from now on arrive.
    fn arrives(&self) {
        let from = self.drawn();
        self.until("new picture on the screen", || self.on_screen().is_some_and(|n| n > from));
    }

    fn say(&self, size: (u32, u32), largest: (u32, u32), draw: bool) {
        say(self.dir.path(), size, largest, draw);
    }

    /// The core repeats its last picture from here on: its number.
    fn stand_still(&self, size: (u32, u32), largest: (u32, u32)) -> u32 {
        self.say(size, largest, false);
        let mut last = self.drawn();
        loop {
            std::thread::sleep(Duration::from_millis(150));
            match self.drawn() {
                now if now == last => return now,
                now => last = now,
            }
        }
    }

    fn command(&self, line: &str) {
        let mut fifo = std::fs::File::options().write(true).custom_flags(libc::O_NONBLOCK).open(self.path("tmp/pocket-core.cmd")).unwrap();
        writeln!(fifo, "{line}").unwrap();
    }

    /// A command and pocket-core's word that it is done.
    fn command_done(&self, line: &str, word: &str) {
        let before = self.text("core.out").matches(word).count();
        self.command(line);
        self.until(word, || self.text("core.out").matches(word).count() > before);
    }

    fn ask_bridge(&self, command: &str) {
        let answer = ipc::request_at(&self.path("i"), ipc::RUN_COMMAND, command, Duration::from_secs(10));
        assert!(answer.is_ok_and(|r| ipc::all_succeeded(&r)), "{command}");
    }

    /// How often pocket-core read pixels from the GPU.
    fn reads(&self) -> usize {
        self.text("gpu/trace").lines().filter(|l| l.starts_with("read ")).count()
    }

    /// The process's descriptors for pictures' memory.
    fn memory(&self, of: &Child) -> usize {
        let all = std::fs::read_dir(format!("/proc/{}/fd", of.id())).unwrap();
        all.flatten().filter(|e| std::fs::read_link(e.path()).is_ok_and(|to| to.to_string_lossy().starts_with("/memfd:bo "))).count()
    }

    fn signal(&self, to: &Child, signal: i32) {
        // SAFETY: a child of ours that nobody waited for yet.
        unsafe { libc::kill(to.id() as i32, signal) };
    }

    /// The state in slot 1's picture, saved now.
    fn saved_picture(&self) -> Option<u32> {
        let png = self.path("states/n64/game.pstate.png");
        let _ = std::fs::remove_file(&png);
        self.command("save 1");
        self.until("the save's picture", || png.exists());
        png_number(&png)
    }

    /// Ends the game without its exit save; the log.
    fn end(mut self) -> String {
        self.command(pocket_ui::control::QUIT_WITHOUT_SAVING);
        self.until_gone();
        self.log()
    }

    fn until_gone(&mut self) {
        let start = Instant::now();
        while self.core.try_wait().unwrap().is_none() {
            assert!(start.elapsed() < Duration::from_secs(30), "pocket-core didn't end\n{}", self.log());
            std::thread::sleep(Duration::from_millis(10));
        }
    }
}

fn until(what: &str, mut ok: impl FnMut() -> bool) {
    let start = Instant::now();
    while !ok() {
        assert!(start.elapsed() < Duration::from_secs(30), "no {what} after 30 s");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// Tells the core what to draw. Written in place, as the core has the file open: always the same length.
fn say(dir: &Path, (w, h): (u32, u32), (mw, mh): (u32, u32), draw: bool) {
    let line = format!("{w:4} {h:4} {mw:4} {mh:4} {}\n", u8::from(draw));
    std::fs::File::options().create(true).truncate(false).write(true).open(dir.join("stub/say")).unwrap().write_all_at(line.as_bytes(), 0).unwrap();
}

/// The number in a picture whose four quarters are where the core put them.
fn number((w, h): (u32, u32), at: impl Fn(u32, u32) -> [u8; 3]) -> Option<u32> {
    let near = |a: [u8; 3], b: [u8; 3]| a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 3);
    let [r, n, b, g] = [(1, 1), (3, 1), (1, 3), (3, 3)].map(|(x, y)| at(w * x / 4, h * y / 4));
    (near(r, [255, 0, 0]) && near(b, [0, 0, 255]) && near(g, [0, 255, 0]) && n[2].abs_diff(128) <= 3).then(|| u32::from(n[0]) | u32::from(n[1]) << 8)
}

fn png_number(file: &Path) -> Option<u32> {
    let (w, h, rgba) = pocket_ui::bezel::decode_png_rgba_bytes(&std::fs::read(file).unwrap()).expect("a picture");
    number((w, h), |x, y| rgba[((y * w + x) * 4) as usize..][..3].try_into().unwrap())
}

/// The value after `key` in the line of the ring's end.
fn told(log: &str, key: &str) -> u32 {
    super::field(log, "[brick-gles] dmabuf: ", key).parse().unwrap_or_else(|_| panic!("{key} in {log}"))
}

#[test]
fn a_core_shows_through_the_bridge_without_reading_back() {
    for top_left in [false, true] {
        let env: &[_] = if top_left { &[("STUB_TOP_LEFT", "1")] } else { &[] };
        let play = Play::on(Start { env, ..Start::default() });
        let (reads, from) = (play.reads(), play.drawn());
        play.until("a second of pictures", || play.drawn() > from + 90);
        play.arrives();
        assert_eq!(play.reads(), reads, "pixels were read while the game ran\n{}", play.log());
        assert_eq!((play.memory(&play.core), play.memory(&play.bridge)), (4, 4), "four pictures' memory on both sides");
        // Standing still, the screen ends on the very last picture.
        let last = play.stand_still((160, 120), (160, 120));
        play.until("the last picture", || play.on_screen() == Some(last));
        assert_eq!(play.text("stub/dirty"), "", "GL as the core left it");
        let bridge = play.text("bridge.log");
        assert!(!bridge.contains("doesn't read"), "{bridge}");
        let log = play.end();
        assert_eq!((log.matches(ON).count(), log.matches(OFF).count()), (1, 0), "{log}");
        assert!(log.contains("dmabuf on: 160x120 XB24 linear, 4 buffers"), "{log}");
        assert!(told(&log, "shown=") > 90 && told(&log, "snapshots=") == 0, "{log}");
    }
}

/// Without the switch, or where another way has the frames, the driver isn't asked for anything of this and pocket-fb gives nothing.
#[test]
fn nothing_of_it_runs_unless_asked_for() {
    let off: [&[(&str, &str)]; 4] = [
        &[("POCKET_CORE_BRICK_DMABUF", "0")],
        &[("POCKET_CORE_BRICK_DMABUF", "yes")],
        &[("POCKET_CORE_BRICK_READBACK", "off")],
        &[("POCKET_CORE_BRICK_WINDOW", "pbuffer")],
    ];
    for env in off {
        let play = Play::new(Start { env, ..Start::default() });
        play.until("pictures", || play.drawn() > 60);
        let new: Vec<String> = [play.text("gpu/trace"), play.text("bridge/trace")].concat().lines().filter(|l| !l.starts_with("read ")).map(String::from).collect();
        assert!(new.is_empty(), "{env:?}: {new:?}");
        assert_eq!(play.memory(&play.core), 0, "{env:?}");
        if env[0].0 != "POCKET_CORE_BRICK_READBACK" {
            play.arrives();
        }
        let log = play.end();
        assert!(!log.contains(ON) && !log.contains(OFF), "{env:?}: {log}");
        assert_eq!(log.matches("[brick-gles] dmabuf ignored: ").count(), usize::from(env[0].0 != "POCKET_CORE_BRICK_DMABUF"), "{env:?}: {log}");
    }
}

/// `linear` renders into the ring's memory and hands nothing over, with the read-back and without.
#[test]
fn linear_measures_the_memory_and_hands_nothing_over() {
    for readback in ["on", "off"] {
        let play = Play::new(Start { env: &[("POCKET_CORE_BRICK_DMABUF", "linear"), ("POCKET_CORE_BRICK_READBACK", readback)], ..Start::default() });
        play.until("pictures", || play.drawn() > 60);
        assert_eq!((play.memory(&play.core), play.memory(&play.bridge)), (4, 0));
        assert_eq!(play.text("bridge/trace").lines().filter(|l| l.starts_with("image")).count(), 0);
        if readback == "on" {
            play.arrives();
        }
        assert_eq!(play.text("stub/dirty"), "");
        play.say((200, 160), (240, 200), true);
        play.until("a ring of the new size", || play.text("gpu/trace").matches("image 200").count() == 4);
        assert_eq!(play.memory(&play.core), 4);
        let log = play.end();
        assert_eq!(log.matches("[brick-gles] dmabuf=linear: rendered into 4 linear buffers of 160x120").count(), 1, "{log}");
        assert!(!log.contains(ON) && !log.contains(OFF), "{log}");
    }
}

#[test]
fn a_missing_gbm_symbol_only_turns_dmabuf_off() {
    let play = Play::new(Start { old_gbm: true, ..Start::default() });
    play.until("the reason", || play.log().contains(OFF));
    play.arrives();
    let log = play.end();
    assert!(log.contains("GBM render device") && log.contains("gbm_bo_create"), "{log}");
}

/// Every way it can fail to start: one line, nothing left behind, and the pictures go on as without it.
#[test]
fn each_failure_falls_back_once() {
    let cases: [(&str, Start); 6] = [
        ("offers no GPU buffers", Start { plain_bridge: true, ..Start::default() }),
        ("not linear", Start { core: &[("tiled", "")], ..Start::default() }),
        ("gbm_bo_get_fd", Start { core: &[("no-fd", "")], ..Start::default() }),
        ("eglCreateImageKHR", Start { core: &[("refuse", "")], ..Start::default() }),
        ("can't draw from this memory", Start { bridge: &[("refuse", "")], ..Start::default() }),
        ("gbm_bo_create", Start { old_gbm: true, ..Start::default() }),
    ];
    std::thread::scope(|s| {
        for (why, start) in cases {
            s.spawn(move || {
                let play = Play::new(start);
                play.until("the reason", || play.log().contains(OFF));
                read_back_for_good(play, why, false);
            });
        }
    });
}

/// The game goes on with every picture read back, `why` was said once and nothing of the ring is left. The bridge has the last picture's
/// memory until the next.
fn read_back_for_good(play: Play, why: &str, was_on: bool) {
    play.arrives();
    let (reads, from) = (play.reads(), play.drawn());
    play.until("more pictures", || play.drawn() > from + 40);
    play.arrives();
    assert!(play.reads() >= reads + 40, "{why}: read back");
    assert_eq!((play.memory(&play.core), play.memory(&play.bridge)), (0, 0), "{why}: descriptors left");
    assert_eq!(play.text("stub/dirty"), "", "{why}");
    let log = play.end();
    let said: Vec<&str> = log.lines().filter_map(|l| l.strip_prefix(OFF)).collect();
    assert!(said.len() == 1 && said[0].contains(why), "{why}: {said:?}\n{log}");
    assert_eq!((log.matches(ON).count(), log.matches("[brick-gles] dmabuf: ").count()), (usize::from(was_on), usize::from(was_on)), "{why}: {log}");
}

#[test]
fn a_failure_in_the_game_falls_back_once() {
    std::thread::scope(|s| {
        s.spawn(|| {
            // pocket-fb loses its GPU: it takes the interface back.
            let play = Play::on(Start::default());
            std::fs::write(play.path("bridge/lost"), "").unwrap();
            play.until("the reason", || play.log().contains(OFF));
            read_back_for_good(play, "took the GPU buffers back", true);
        });
        s.spawn(|| {
            // No answer for the buffers of a new size.
            let play = Play::on(Start::default());
            play.ask_bridge("pocket_quiet on");
            play.say((80, 60), (160, 120), true);
            play.until("the reason", || play.log().contains(OFF));
            play.ask_bridge("pocket_quiet off");
            read_back_for_good(play, "didn't answer", true);
        });
        s.spawn(|| {
            // No descriptor left for the wire. libwayland would end the connection over it.
            let play = Play::on(Start::default());
            for size in [(80, 60), (120, 80)] {
                play.say(size, (160, 120), true);
                play.arrives();
            }
            let open = std::fs::read_dir(format!("/proc/{}/fd", play.core.id())).unwrap().count() as u64;
            let limit = |to: u64| {
                let new = libc::rlimit { rlim_cur: to, rlim_max: 1024 };
                // SAFETY: our child, a valid limit.
                assert_eq!(unsafe { libc::prlimit(play.core.id() as i32, libc::RLIMIT_NOFILE, &new, std::ptr::null_mut()) }, 0);
            };
            limit(open - 1);
            // The size the window's ordinary buffers have, and the ring no longer.
            play.say((160, 120), (160, 120), true);
            play.until("the reason", || play.log().contains(OFF));
            limit(1024);
            read_back_for_good(play, "no descriptors left", true);
        });
        s.spawn(|| {
            // The memory for a larger picture isn't there.
            let play = Play::on(Start::default());
            std::fs::write(play.path("gpu/bos"), "2").unwrap();
            play.say((200, 160), (240, 200), true);
            play.until("the reason", || play.log().contains(OFF));
            read_back_for_good(play, "gbm_bo_create", true);
        });
        s.spawn(|| {
            // The bridge is gone, and the window with it: the game ends as it does without all this.
            let mut play = Play::on(Start::default());
            play.bridge.kill().unwrap();
            play.until_gone();
            assert_eq!(play.log().matches(ON).count(), 1);
            assert!(play.log().matches(OFF).count() <= 1, "{}", play.log());
        });
    });
}

#[test]
fn failed_setup_closes_every_descriptor() {
    std::thread::scope(|s| {
        for made in ["1", "2", "3"] {
            s.spawn(move || {
                let play = Play::new(Start { core: &[("bos", made)], ..Start::default() });
                play.until("the reason", || play.log().contains(OFF));
                let trace = play.text("gpu/trace");
                let count = |what: &str| trace.lines().filter(|l| l.split(' ').next() == Some(what)).count().to_string();
                assert_eq!((count("texture").as_str(), count("texture-gone").as_str()), (made, made), "{trace}");
                read_back_for_good(play, "gbm_bo_create", false);
            });
        }
    });
}

/// The core's largest picture changes: a whole new ring, the old one's memory closed on both sides. And again and again, with two sizes in
/// each: pocket-fb takes 16 buffers from a game at once.
#[test]
fn a_size_change_swaps_the_whole_ring() {
    let play = Play::on(Start::default());
    play.say((200, 160), (240, 200), true);
    play.until("memory of the new size", || play.text("gpu/trace").matches("image 200").count() == 4);
    play.arrives();
    play.until("the old memory gone", || (play.memory(&play.core), play.memory(&play.bridge)) == (4, 4));
    let (reads, gone) = (play.reads(), play.text("gpu/trace").matches("texture-gone").count());
    assert_eq!(gone, 4, "the old ring's textures");
    for round in 0..12 {
        let largest = if round % 2 == 0 { (320, 240) } else { (240, 200) };
        for size in [largest, (120, 80 + 2 * round), (160, 120)] {
            play.say(size, largest, true);
            play.arrives();
        }
    }
    assert_eq!(play.reads(), reads, "read back\n{}", play.log());
    assert_eq!(play.text("stub/dirty"), "");
    // pocket-fb has a descriptor for each buffer: four slots, two sizes.
    play.until("one ring's memory", || (play.memory(&play.core), play.memory(&play.bridge)) == (4, 8));
    let log = play.end();
    assert_eq!((log.matches(ON).count(), log.matches(OFF).count()), (1, 0), "{log}");
}

/// Sizes that change while pocket-fb can't give anything back: the same limit, with every buffer it can have in its hands.
#[test]
fn repeated_size_changes_stay_below_the_bridges_limit() {
    let play = Play::on(Start::default());
    for round in 0..8 {
        let largest = if round % 2 == 0 { (240, 200) } else { (160, 120) };
        play.signal(&play.bridge, libc::SIGSTOP);
        let from = play.drawn();
        play.until("pictures without the bridge", || play.drawn() > from + 8);
        play.say((120, 100), largest, true);
        std::thread::sleep(Duration::from_millis(60));
        play.signal(&play.bridge, libc::SIGCONT);
        play.arrives();
        // More sizes than a slot keeps.
        for size in [(100, 80), (80, 60)] {
            play.say(size, largest, true);
            play.arrives();
        }
    }
    // pocket-fb has a descriptor for each buffer: four slots, two sizes.
    play.until("one ring's memory", || (play.memory(&play.core), play.memory(&play.bridge)) == (4, 8));
    let log = play.end();
    assert_eq!((log.matches(ON).count(), log.matches(OFF).count()), (1, 0), "{log}");
}

/// The bridge stands still, so pictures are left out, and then the game pauses: the picture of the pause, of a save and of the pause menu
/// is the core's last one, read from the GPU once for all of them.
#[test]
fn the_pause_picture_is_the_last_one() {
    let _shots = SHOTS.lock().unwrap_or_else(|e| e.into_inner());
    for left_out in [false, true] {
        let play = Play::on(Start::default());
        let reads = play.reads();
        if left_out {
            play.signal(&play.bridge, libc::SIGSTOP);
            let from = play.drawn();
            play.until("pictures without the bridge", || play.drawn() > from + 20);
        }
        play.command_done("pause", "paused");
        let last = play.drawn() & 0xffff;
        assert_eq!(play.reads(), reads, "nobody asked yet");
        assert_eq!(play.saved_picture(), Some(last), "left out: {left_out}");
        if left_out {
            // The bridge doesn't answer, so the menu's picture is pocket-core's own copy.
            let seq = std::process::id();
            play.command_done(&format!("shot {seq}"), "(CPU copy)");
            let shot = pocket_ui::preview::wait_for_shot(Path::new(pocket_ui::preview::SHOT_FILE), seq, Duration::from_secs(5)).unwrap().pixels;
            assert_eq!(number((shot.w, shot.h), |x, y| rgb(shot.px[(y * shot.w + x) as usize])), Some(last));
        }
        assert_eq!(play.saved_picture(), Some(last));
        assert_eq!(play.reads(), reads + 1, "read once, however many ask");
        play.signal(&play.bridge, libc::SIGCONT);
        play.command_done("resume", "play resumed");
        play.arrives();
        play.command_done("pause", "paused");
        let later = play.drawn() & 0xffff;
        assert!(later != last && play.saved_picture() == Some(later), "a later pause has its own");
        assert_eq!(play.reads(), reads + 2);
        let log = play.end();
        assert_eq!(told(&log, "snapshots="), 2, "{log}");
        if left_out {
            assert!(told(&log, "dropped=") > 0, "{log}");
        } else {
            assert!(told(&log, "shown=") > 0, "{log}");
        }
    }
}

/// `preview::SHOT_FILE` and `preview::FILE` are one place on the machine.
static SHOTS: std::sync::Mutex<()> = std::sync::Mutex::new(());

fn rgb(p: u32) -> [u8; 3] {
    [(p >> 16) as u8, (p >> 8) as u8, p as u8]
}

#[test]
fn the_pause_menu_gets_its_pictures_without_a_last_frame() {
    let _shots = SHOTS.lock().unwrap_or_else(|e| e.into_inner());
    let play = Play::on(Start::default());
    play.command_done("pause", "paused");
    let last = play.drawn() & 0xffff;
    play.until("the pause's picture on the screen", || play.on_screen() == Some(last));
    let reads = play.reads();
    let shown = |seq: u32, by: &str| {
        play.command_done(&format!("shot {seq}"), by);
        let shot = pocket_ui::preview::wait_for_shot(Path::new(pocket_ui::preview::SHOT_FILE), seq, Duration::from_secs(5)).unwrap().pixels;
        play.command_done(&format!("preview 160 120 {seq}"), by);
        let (_, images) = pocket_ui::preview::decode(&std::fs::read(pocket_ui::preview::FILE).unwrap()).unwrap();
        let whole = images.last().unwrap();
        [&shot, whole].map(|i| number((i.w, i.h), |x, y| rgb(i.px[(y * i.w + x) as usize])))
    };
    // Drawn by the bridge from the memory it has, with nothing read here.
    assert_eq!(shown(std::process::id() ^ 0x5000_0000, "by the bridge's GPU"), [Some(last); 2]);
    assert_eq!(play.reads(), reads);
    assert_eq!(play.saved_picture(), Some(last));
    // Without its answer pocket-core copies the picture itself.
    play.signal(&play.bridge, libc::SIGSTOP);
    assert_eq!(shown(std::process::id() ^ 0x6000_0000, "(CPU copy)"), [Some(last); 2]);
    play.signal(&play.bridge, libc::SIGCONT);
    assert_eq!(play.reads(), reads + 1);
    play.command("quit");
    let mut play = play;
    play.until_gone();
    assert_eq!(told(&play.log(), "snapshots="), 1, "the exit save took the pause's picture\n{}", play.log());
    let exit = std::fs::read_dir(play.path("states/n64")).unwrap().flatten().map(|e| e.path()).find(|p| p.to_string_lossy().ends_with(".auto.z.png")).expect("the exit save's picture");
    assert_eq!(png_number(&exit), Some(last));
}

/// pocket-fb answers for new buffers only once its quiet is over, and the game's wake can come before that. A size that changes just then
/// is read back meanwhile, and the ring goes on afterwards.
#[test]
fn a_new_size_around_a_sleep_waits_for_the_bridge() {
    std::thread::scope(|s| {
        // A smaller picture in the same memory, and memory of another size.
        for largest in [(160, 120), (240, 200)] {
            s.spawn(move || {
                let play = Play::on(Start::default());
                play.command_done("sleep", "asleep");
                play.ask_bridge("pocket_quiet on");
                play.say((120, 100), largest, true);
                std::thread::sleep(Duration::from_millis(300));
                let from = play.drawn();
                play.command_done("wake", "awake");
                play.until("pictures in the quiet", || play.drawn() > from + 20);
                assert!(!play.log().contains(OFF), "{}", play.log());
                play.ask_bridge("pocket_quiet off");
                play.arrives();
                // On the GPU again by itself.
                let (mut reads, mut since) = (play.reads(), play.drawn());
                play.until("the ring back", || {
                    if play.reads() != reads {
                        (reads, since) = (play.reads(), play.drawn());
                    }
                    play.drawn() > since + 60
                });
                play.arrives();
                assert_eq!(play.memory(&play.core), 4);
                assert_eq!(play.text("stub/dirty"), "");
                let log = play.end();
                assert_eq!((log.matches(ON).count(), log.matches(OFF).count()), (1, 0), "{log}");
            });
        }
    });
}

/// The Soft look: drawn by pocket-fb over pictures in GPU memory, by pocket-core into the ones read back, never both.
#[test]
fn the_soft_look_tints_once_on_either_way() {
    let play = Play::on(Start::default());
    let red_and_blue = || {
        let fb = std::fs::read(play.path("fb")).unwrap();
        let at = |x: u32, y: u32| ((y * SCREEN.0 + x) * 4) as usize;
        (fb[at(80, 60) + 2], fb[at(80, 180)])
    };
    play.until("the picture as it is", || red_and_blue() == (255, 255));
    let look = pocket_ui::display::Look { warmth: 6, soft: true, ..Default::default() }.clamped();
    let want = {
        let mut px = [0xff_0000u32, 0x00_00ff];
        look.apply_soft(&mut px);
        ((px[0] >> 16) as u8, px[1] as u8)
    };
    assert!(want.1 < 230, "a look that shows: {want:?}");
    let tinted = || {
        let (r, b) = red_and_blue();
        r.abs_diff(want.0) <= 2 && b.abs_diff(want.1) <= 2
    };
    let reads = play.reads();
    play.command("look 6 0");
    play.until("the look", tinted);
    assert_eq!(play.reads(), reads);
    // pocket-fb's copy without its GPU lays a sender's look over every picture.
    std::fs::write(play.path("bridge/lost"), "").unwrap();
    play.until("the reason", || play.log().contains(OFF));
    let from = play.drawn();
    play.until("pictures read back", || play.drawn() > from + 20);
    play.until("the look, once", tinted);
    std::thread::sleep(Duration::from_millis(200));
    assert!(tinted(), "{:?}, wanted {want:?}", red_and_blue());
}

/// A game that stands still hands no picture over (a loading screen): the volume bar comes and goes over the one that stays, and a look
/// changes its colours, with nothing drawn by the core and nothing read back.
#[test]
fn a_picture_that_stays_follows_the_overlay_and_the_look() {
    let play = Play::on(Start::default());
    let last = play.stand_still((160, 120), (160, 120));
    play.until("the last picture", || play.on_screen() == Some(last));
    let screen = || std::fs::read(play.path("fb")).unwrap();
    let (still, reads) = (screen(), play.reads());
    // Light letters and the bar, in the top quarter.
    let bar = |fb: &[u8]| fb.chunks_exact(4).zip(still.chunks_exact(4)).take((SCREEN.0 * SCREEN.1 / 4) as usize).filter(|(now, before)| now != before).count() > 200;
    play.command("osd Volume|60%|0.600|0");
    play.until("the volume bar", || bar(&screen()));
    play.until("the picture without it", || screen() == still);
    let look = pocket_ui::display::Look { warmth: 6, soft: true, ..Default::default() }.clamped();
    let mut blue = [0x00_00ffu32];
    look.apply_soft(&mut blue);
    let shows = |want: u8| {
        let fb = screen();
        fb[((180 * SCREEN.0 + 80) * 4) as usize].abs_diff(want) <= 2
    };
    assert!(blue[0] < 230 && shows(255), "a look that shows: {blue:?}");
    play.command("look 6 0");
    play.until("the look", || shows(blue[0] as u8));
    play.command("look 0 0");
    play.until("the picture as it was", || screen() == still);
    assert_eq!((play.drawn(), play.reads()), (last, reads), "nothing new was drawn or read");
    // And on again.
    play.say((160, 120), (160, 120), true);
    play.arrives();
    let log = play.end();
    assert_eq!((log.matches(ON).count(), log.matches(OFF).count()), (1, 0), "{log}");
}
