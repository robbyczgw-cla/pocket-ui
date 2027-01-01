//! A on the Cabinet's playing TV goes on with the very game the TV plays (`pocket_ui::showcase`), against a stub core
//! built from C here that counts its frames and shows the count in its picture: the run handed over by `pocket-core
//! --showcase` stops at a picture, its state is that picture's moment, and a game loaded from the state draws the next
//! frame, not the first one. A run that is stopped (another game chosen) leaves nothing behind. Whatever the player has of
//! the game by then, or a patch for it, is what the game starts with instead: the core never gets the run's memory.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use pocket_ui::libretro::Core;
use pocket_ui::showcase;

const STUB: &str = concat!(r#"#define WIDTH 160
#define HEIGHT 144
#define FPS 60.0
#define RATE 48000.0
#define NO_SRAM
#define retro_run stub_default_run
#define retro_serialize_size stub_default_size
#define retro_serialize stub_default_serialize
#define retro_unserialize stub_default_unserialize

"#, include_str!("../scripts/crash-sweep/stub-core.c"), r#"
#undef retro_run
#undef retro_serialize_size
#undef retro_serialize
#undef retro_unserialize
/* Frame n shows n in the original 0RGB1555 contract, expanded to the common XRGB8888 buffer. */
void retro_run(void) {
    frame++;
    unsigned p = (frame & 0x7fff) | 0x4210;
    unsigned rgb = ((p >> 10 & 31) * 255 / 31) << 16 | ((p >> 5 & 31) * 255 / 31) << 8 | (p & 31) * 255 / 31;
    for (unsigned i = 0; i < WIDTH * HEIGHT; i++) fb[i] = rgb;
    if (video) video(fb, WIDTH, HEIGHT, WIDTH * 4);
    stub_sound();
}
size_t retro_serialize_size(void) { return 4; }
bool retro_serialize(void *d, size_t s) { if (s < 4) return false; memcpy(d, &frame, 4); return true; }
bool retro_unserialize(const void *d, size_t s) { if (s < 4) return false; memcpy(&frame, d, 4); return true; }
"#);
/// The count a stub frame shows, from a 0RGB pixel of it: the bits the stub keeps lit left out (two frames in a row
/// still differ, in the lowest bit).
fn count_of(px: u32) -> u32 {
    let (r, g, b) = ((px >> 16 & 0xff) >> 3, (px >> 8 & 0xff) >> 3, (px & 0xff) >> 3);
    (r << 10 | g << 5 | b) & 0x7fff & !0x4210
}

fn shown(n: u32) -> u32 {
    n & 0x7fff & !0x4210
}

/// The same game with a battery save, in its state too. `half_state` in its folder: the state it is given puts its save in
/// place, and then it refuses it; `half_state` holding `s`: its save also has another size from then on.
const HALF: &str = concat!(r#"#define WIDTH 160
#define HEIGHT 144
#define SRAM_SIZE 64
#define retro_unserialize stub_default_unserialize
#define retro_load_game stub_default_load
#define retro_get_memory_size stub_default_memory

"#, include_str!("../scripts/crash-sweep/stub-core.c"), r#"
#undef retro_unserialize
#undef retro_load_game
#undef retro_get_memory_size
#include <stdio.h>
#include <stdlib.h>
static size_t have = sizeof sram;
static FILE *beside(const char *name, const char *how) {
    char at[4096];
    snprintf(at, sizeof at, "%s/%s", getenv("STUB_DIR"), name);
    return fopen(at, how);
}
bool retro_load_game(const struct game *g) { memset(sram, 7, sizeof sram); return stub_default_load(g); }
size_t retro_get_memory_size(unsigned id) { return id == 0 ? have : 0; }
bool retro_unserialize(const void *d, size_t s) {
    FILE *f = beside("half_state", "r");
    if (!f) return stub_default_unserialize(d, s);
    if (fgetc(f) == 's') have = 32;
    fclose(f);
    memset(sram, 9, sizeof sram);
    return false;
}
"#);

/// The states' folder is one for the whole process (`slots::states_dir`): every test's games have names of their own.
fn states() -> &'static Path {
    static DIR: std::sync::OnceLock<tempfile::TempDir> = std::sync::OnceLock::new();
    DIR.get_or_init(|| {
        let dir = tempfile::Builder::new().prefix("pocketui-showcase-states-").tempdir().unwrap();
        std::env::set_var("POCKETUI_STATES", dir.path());
        dir
    })
    .path()
}

struct Setup {
    _guard: tempfile::TempDir,
    dir: PathBuf,
    core: PathBuf,
    rom: PathBuf,
}

impl Setup {
    fn new(name: &str) -> Setup {
        Self::with(name, STUB)
    }

    fn with(name: &str, stub: &str) -> Setup {
        states();
        let guard = tempfile::Builder::new().prefix(&format!("pocketui-showcase-{name}-")).tempdir().unwrap();
        let dir = guard.path().to_path_buf();
        std::fs::create_dir_all(dir.join("roms/gb")).unwrap();
        std::fs::create_dir_all(dir.join("data")).unwrap();
        std::fs::write(dir.join("stub.c"), stub).unwrap();
        let core = dir.join("stub_libretro.so");
        let out = std::process::Command::new("cc")
            .args(["-shared", "-fPIC", "-o"])
            .arg(&core)
            .arg(dir.join("stub.c")).arg("-lm")
            .output()
            .expect("the showcase hand-over tests build a stub core and need a C compiler (cc)");
        assert!(out.status.success(), "cc: {}", String::from_utf8_lossy(&out.stderr));
        let rom = dir.join(format!("roms/gb/Showcase {name}.gb"));
        std::fs::write(&rom, [0u8; 64]).unwrap();
        Setup { _guard: guard, dir, core, rom }
    }

    /// `pocket-core --showcase` on the stub, writing to `out`, its /tmp in the test folder.
    fn run(&self, out: &Path) -> std::process::Child {
        std::process::Command::new(env!("CARGO_BIN_EXE_pocket-core"))
            .arg("--showcase")
            .arg(&self.core)
            .arg(&self.rom)
            .args(["--system", "gb", "--out"])
            .arg(out)
            .args(["--size", "90x70", "--seconds", "20"])
            .env("TMPDIR", &self.dir)
            .env("STUB_DIR", &self.dir)
            .env("POCKETUI_DATA", self.dir.join("data"))
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap()
    }

    /// A shell that starts the run as pocket-ui does: `start` is the run's command line, `$$` in it the shell. It notes the
    /// run's process id and goes on with `then`.
    fn shell(&self, out: &Path, start: &str, then: &str) -> Starter {
        let script = format!(r#"export POCKETUI_SHOWCASE_STARTER=$$; {start} >/dev/null & echo $! >pid.new && mv pid.new pid; {then}"#);
        let child = std::process::Command::new("sh")
            .args(["-c", &script, "sh"])
            .arg(env!("CARGO_BIN_EXE_pocket-core"))
            .arg("--showcase")
            .arg(&self.core)
            .arg(&self.rom)
            .args(["--system", "gb", "--out"])
            .arg(out)
            .args(["--size", "90x70", "--seconds", "20"])
            .env("TMPDIR", &self.dir)
            .env("STUB_DIR", &self.dir)
            .env("POCKETUI_DATA", self.dir.join("data"))
            .current_dir(&self.dir)
            .spawn()
            .unwrap();
        Starter(child)
    }

    /// The run a [`Setup::shell`] started.
    fn player(&self) -> u32 {
        std::fs::read_to_string(self.dir.join("pid")).unwrap().trim().parse().unwrap()
    }

    /// Waits until the run has shown a few screens on the TV.
    fn playing(&self, out: &Path) {
        let mut reader = showcase::Reader::new(out);
        let t = Instant::now();
        let mut screens = 0;
        while screens < 5 && t.elapsed() < Duration::from_secs(10) {
            if reader.take().is_some() {
                screens += 1;
            }
            std::thread::sleep(Duration::from_millis(5));
        }
        assert_eq!(screens, 5, "the TV plays");
    }

    /// The run named `run` is asked for the hand-over, and ends.
    fn asked(&self, run: &str, meanwhile: impl FnOnce()) -> PathBuf {
        let out = self.dir.join(format!("{run}.frame"));
        let mut child = self.run(&out);
        self.playing(&out);
        meanwhile();
        unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGUSR1) };
        let status = ends(&mut child, Duration::from_secs(5)).expect("the run ends once it is asked");
        assert!(status.success());
        out
    }

    fn load(&self) -> Core {
        Core::load(&self.core, &self.rom, &self.dir, &self.dir.join("roms/gb"), &[]).unwrap()
    }

    /// As pocket-core goes on from the run (`continue_showcase`).
    fn goes_on(&self, core: &mut Core, out: &Path) -> Result<(), String> {
        showcase::continue_from(core, &self.dir.join("data"), "gb", &self.rom, &self.core, &showcase::hand_state(out), Duration::ZERO)
    }

    /// Everything a player can have of the game, or have put beside it: a name for it, and how it comes.
    fn whats_there(&self) -> Vec<(&'static str, PathBuf)> {
        let stem = self.rom.file_stem().unwrap().to_str().unwrap();
        let (roms, moments) = (self.dir.join("roms/gb"), states().join("gb"));
        vec![
            ("the original's battery save", roms.join(format!("{stem}.srm"))),
            ("a patched edition's battery save", roms.join(format!("{stem}.patch-00112233.srm"))),
            ("the original's Continue", moments.join(format!("{stem}.pstate.auto.z"))),
            ("one from before they were packed", moments.join(format!("{stem}.pstate.auto"))),
            ("a Continue a start had taken", moments.join(format!("{stem}.pstate.auto.z.taken"))),
            ("a patched edition's Continue", moments.join(format!("{stem}.patch-00112233.pstate.auto.z"))),
            ("a slot", moments.join(format!("{stem}.pstate3"))),
            ("a patch", roms.join(format!("{stem}.ips"))),
            ("one among several", roms.join(format!("patches/{stem}/Hard.ips"))),
        ]
    }
}

/// A shell standing in for pocket-ui: ended with the test, however it ends.
struct Starter(std::process::Child);

impl Drop for Starter {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

/// Still a process, and not one that only waits to be collected.
fn runs(pid: u32) -> bool {
    std::fs::read_to_string(format!("/proc/{pid}/stat")).is_ok_and(|stat| stat.rsplit_once(')').is_some_and(|(_, rest)| !rest.trim_start().starts_with('Z')))
}

fn gone(pid: u32) -> bool {
    let t = Instant::now();
    while runs(pid) && t.elapsed() < Duration::from_secs(8) {
        std::thread::sleep(Duration::from_millis(20));
    }
    !runs(pid)
}

fn ends(child: &mut std::process::Child, within: Duration) -> Option<std::process::ExitStatus> {
    let t = Instant::now();
    while t.elapsed() < within {
        if let Some(s) = child.try_wait().unwrap() {
            return Some(s);
        }
        std::thread::sleep(Duration::from_millis(5));
    }
    let _ = child.kill();
    let _ = child.wait();
    None
}

/// pocket-ui starts the TV's player from a thread that ends right after, and a busy machine can keep that thread alive
/// until the player is well under way. The player belongs to pocket-ui's process, not to that thread.
#[test]
fn the_tv_plays_on_when_the_thread_that_started_it_has_ended() {
    let s = Setup::new("starter");
    let out = s.dir.join("run.frame");
    let mut child = std::thread::scope(|scope| {
        let starter = scope.spawn(|| {
            let child = s.run(&out);
            s.playing(&out);
            child
        });
        starter.join().unwrap()
    });
    // A signal at the thread's end would have ended it long before this.
    std::thread::sleep(Duration::from_secs(1));
    assert!(child.try_wait().unwrap().is_none(), "the TV ended with the thread that started it");
    s.playing(&out);
    child.kill().unwrap();
    child.wait().unwrap();
}

/// It does not outlive pocket-ui: a shell stands in for it, starts the player and goes once the TV plays.
#[test]
fn the_tv_ends_when_the_process_that_started_it_is_gone() {
    let s = Setup::new("orphan");
    let out = s.dir.join("run.frame");
    let mut starter = s.shell(&out, r#""$@""#, "while [ ! -e go ]; do sleep 0.02; done");
    s.playing(&out);
    let player = s.player();
    assert!(runs(player));
    std::fs::write(s.dir.join("go"), "").unwrap();
    assert!(starter.0.wait().unwrap().success());
    assert!(gone(player), "the TV plays on without pocket-ui");
}

/// pocket-ui may be gone before the player has looked at it: the player is told who started it.
#[test]
fn the_tv_ends_when_its_starter_was_gone_before_it_looked() {
    let s = Setup::new("early");
    let told = showcase::command(Path::new(env!("CARGO_BIN_EXE_pocket-core")));
    let me = std::ffi::OsString::from(std::process::id().to_string());
    assert!(told.cmd.get_envs().any(|(k, v)| k == "POCKETUI_SHOWCASE_STARTER" && v == Some(&me)), "who started it");
    // The player starts only once the shell that names itself is gone.
    let mut starter = s.shell(&s.dir.join("run.frame"), r#"(while kill -0 $$ 2>/dev/null; do sleep 0.01; done; exec "$@")"#, ":");
    assert!(starter.0.wait().unwrap().success());
    assert!(gone(s.player()), "the TV plays on without pocket-ui");
}

#[test]
fn a_on_the_tv_goes_on_from_the_frame_it_shows() {
    let s = Setup::new("hand");
    let out = s.dir.join("pocket-showcase-1.frame");
    let mut child = s.run(&out);
    s.playing(&out);
    let asked = Instant::now();
    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGUSR1) };
    let status = ends(&mut child, Duration::from_secs(2)).expect("the run ends after handing over");
    assert!(status.success());
    let state = showcase::hand_state(&out);
    let origin = showcase::Origin::of(&s.dir.join("data"), &out, "gb", &s.rom, &s.core).unwrap();
    let frame = showcase::read_hand_frame(&showcase::hand_frame(&out), &origin).expect("the picture it stopped at");
    assert!(asked.elapsed() < Duration::from_millis(500), "handed over at once, not at the next screen: {:?}", asked.elapsed());
    let bytes = std::fs::read(&state).unwrap();
    let at = u32::from_le_bytes(bytes[bytes.len() - 4..].try_into().unwrap());
    assert!(at > 5, "the game ran a while on the TV: frame {at}");
    assert_eq!((frame.w, frame.h), (160, 144), "the game's own picture, not the TV's");
    assert_eq!(count_of(frame.px[0]), shown(at), "the picture is the state's own frame");
    // pocket-core with the state: the next frame, not the game's first.
    let mut core = s.load();
    s.goes_on(&mut core, &out).unwrap();
    assert!(!state.exists(), "the state is used once");
    let (f, ..) = core.run(0);
    let rgb = f.expect("a frame").to_rgb();
    let px = (rgb[0] as u32) << 16 | (rgb[1] as u32) << 8 | rgb[2] as u32;
    assert_eq!(count_of(px), shown(at + 1), "the game goes on with the frame after the TV's");
    assert!(!out.exists(), "the TV's frame file is gone");
}

fn put(at: &Path) {
    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
    std::fs::write(at, b"PATCHEOF").unwrap();
}

/// The number in the picture of the core's next frame: 1 for a game that starts from its beginning.
fn next_frame(core: &Core) -> u32 {
    let (f, ..) = core.run(0);
    let rgb = f.expect("a frame").to_rgb();
    count_of((rgb[0] as u32) << 16 | (rgb[1] as u32) << 8 | rgb[2] as u32)
}

/// The run itself writes nothing down for a game that isn't new any more, or wasn't as it began.
#[test]
fn the_tv_hands_nothing_over_once_the_game_has_something_of_its_own() {
    let s = Setup::new("sender");
    for (n, (what, at)) in s.whats_there().into_iter().enumerate() {
        let out = s.asked(&format!("came-{n}"), || put(&at));
        assert!(!showcase::hand_state(&out).exists() && !showcase::hand_frame(&out).exists(), "{what} came while the TV played");
        // There as the run began, gone by the time it is asked: what it plays was still never a new game.
        let out = s.asked(&format!("went-{n}"), || std::fs::remove_file(&at).unwrap());
        assert!(!showcase::hand_state(&out).exists() && !showcase::hand_frame(&out).exists(), "{what} went while the TV played");
    }
    let out = s.asked("clean", || {});
    assert!(showcase::hand_state(&out).exists() && showcase::hand_frame(&out).exists(), "with none of it the game goes on");
}

/// The game asks once more itself, right before its core would get the run's memory.
#[test]
fn a_game_never_starts_from_the_tv_over_something_of_its_own() {
    let s = Setup::new("receiver");
    for (n, (what, at)) in s.whats_there().into_iter().enumerate() {
        let out = s.asked(&format!("run-{n}"), || {});
        put(&at);
        let mut core = s.load();
        assert!(s.goes_on(&mut core, &out).is_err(), "{what} came before the game started");
        assert_eq!(next_frame(&core), shown(1), "{what}: the core got nothing of the TV's");
        assert!(!showcase::hand_state(&out).exists(), "{what}: the TV's memory is gone");
        std::fs::remove_file(&at).unwrap();
    }
    // Another run's memory under this one's name, and a game that was replaced meanwhile.
    let (one, two) = (s.asked("one", || {}), s.asked("two", || {}));
    std::fs::rename(showcase::hand_state(&one), showcase::hand_state(&two)).unwrap();
    let mut core = s.load();
    assert!(s.goes_on(&mut core, &two).is_err(), "another run's");
    assert_eq!(next_frame(&core), shown(1));
    let out = s.asked("replaced", || {});
    std::fs::write(s.dir.join("new"), [1u8; 64]).unwrap();
    std::fs::rename(s.dir.join("new"), &s.rom).unwrap();
    drop(core);
    let mut core = s.load();
    assert!(s.goes_on(&mut core, &out).is_err(), "another file under the game's name");
    assert_eq!(next_frame(&core), shown(1));
}

/// A core that takes the save out of the run's memory and then refuses the rest: the game's save on the card never becomes
/// the TV's, neither while it plays nor as it ends.
#[test]
fn a_run_refused_half_way_leaves_nothing_in_the_save() {
    for (half, only_a_new_one) in [("", false), ("s", true)] {
        let s = Setup::with(if only_a_new_one { "half-shrunk" } else { "half" }, HALF);
        std::env::set_var("STUB_DIR", &s.dir);
        let out = s.asked("half", || {});
        std::fs::write(s.dir.join("half_state"), half).unwrap();
        let mut core = s.load();
        assert!(s.goes_on(&mut core, &out).is_err());
        assert_eq!(core.needs_fresh(), only_a_new_one, "whether its save could be put back");
        assert_eq!(core.saves_blocked(), only_a_new_one);
        let _ = core.write_sram();
        core.finish_writes();
        drop(core);
        let save = std::fs::read(s.rom.with_extension("srm"));
        if only_a_new_one {
            assert!(save.is_err(), "nothing is written by a core whose save is neither: {save:?}");
        } else if let Ok(save) = save {
            assert_eq!(save, [7u8; 64], "the save is the one that the game began with");
        }
    }
}

#[test]
fn a_run_stopped_hands_nothing_over() {
    // Another game chosen, a page opened: TERM. Nothing for a pocket-core to go on from, nothing left in /tmp.
    let s = Setup::new("term");
    let out = s.dir.join("pocket-showcase-2.frame");
    let mut child = s.run(&out);
    s.playing(&out);
    unsafe { libc::kill(child.id() as libc::pid_t, libc::SIGTERM) };
    assert!(ends(&mut child, Duration::from_secs(2)).is_some());
    for f in [out.clone(), showcase::hand_state(&out), showcase::hand_frame(&out)] {
        assert!(!f.exists(), "{} is left", f.display());
    }
    let left: Vec<_> = std::fs::read_dir(&s.dir).unwrap().flatten().map(|e| e.file_name()).filter(|n| n.to_string_lossy().starts_with("pocket-showcase")).collect();
    assert!(left.is_empty(), "its save folder is gone too: {left:?}");
}

/// The shared fixture advertises this rate; its batches must carry exactly that much time.
#[test]
fn the_shared_stub_delivers_its_advertised_sound_rate() {
    let setup = Setup::new("audio-rate");
    let core = Core::load(&setup.core, &setup.rom, &setup.dir, &setup.dir.join("roms/gb"), &[]).unwrap();
    let mut delivered = 0;
    for _ in 0..60 {
        let (picture, sound, ..) = core.run(0);
        assert!(picture.is_some(), "each run supplies its picture");
        assert!(sound.iter().any(|&s| s != 0), "each run supplies sound");
        assert_eq!(sound.len() % 2, 0, "stereo pairs");
        delivered += sound.len() / 2;
    }
    assert_eq!(delivered, 48000, "one second at the advertised 60 Hz / 48 kHz");
}
