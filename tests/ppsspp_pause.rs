//! A PSP game goes on after everything a player does to it from the pause menu. PPSSPP runs on a thread of its own, and asked
//! for the size of a state it stops that thread until the next save or load: pictures still come, and the game stands still.
//! `common/psp_boot.c` is a core that does the same, with a guest counter that moves only while the game really runs.
//!
//! The callbacks of a loaded core belong to the process, so each test runs in one of its own, which also ends a core that
//! never comes back.

use pocket_ui::libretro::{Calm, Core, Frame};
use pocket_ui::moments::{self, Packed, Rotates, Session};
use pocket_ui::resume_gate::{MomentSaved, Turn};
use pocket_ui::run_ahead::{picture_hash, Off, RunAhead};
use pocket_ui::timeline::{self, Caps, Moment, Timeline};
use pocket_ui::{slots, state_file};
use std::cell::Cell;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::time::{Duration, Instant};

const MIB: usize = 1 << 20;
const CHILD: &str = "POCKET_PSP_PAUSE";
/// Everything in here takes a few seconds; a game that hangs takes forever.
const LIMIT: Duration = Duration::from_secs(60);
/// Pictures of the game that still wait to be drawn when its thread is woken.
const WAITING: i32 = 2;

/// Entries of the stub, by their number in it.
const SIZE: i32 = 4;
const SAVE: i32 = 5;
const LOAD: i32 = 6;
const UNLOAD: i32 = 10;

struct Psp {
    root: PathBuf,
    core: PathBuf,
    /// The game's states: `<root>/states/psp/Game…`.
    base: PathBuf,
    lib: libloading::Library,
    now: Cell<Instant>,
}

/// Runs `test` in a process of its own, named as the test that calls this.
fn psp(name: &str, test: impl FnOnce(Psp)) {
    const FILE: &str = "ppsspp_libretro.so";
    if let Some(root) = std::env::var_os(CHILD) {
        let root = PathBuf::from(root);
        let core = root.join(FILE);
        let lib = unsafe { libloading::Library::new(&core).unwrap() };
        let base = root.join("states/psp/Game");
        std::fs::create_dir_all(base.parent().unwrap()).unwrap();
        return test(Psp { root, core, base, lib, now: Cell::new(Instant::now()) });
    }
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("psp_boot.c");
    std::fs::write(&source, include_str!("common/psp_boot.c")).unwrap();
    std::fs::write(root.path().join("Game.iso"), b"game").unwrap();
    let built = std::process::Command::new("cc").args(["-shared", "-fPIC", "-o"]).arg(root.path().join(FILE)).arg(&source).arg("-lpthread").output().expect("a C compiler (cc)");
    assert!(built.status.success(), "cc: {}", String::from_utf8_lossy(&built.stderr));
    let said = root.path().join("said");
    let out = std::fs::File::create(&said).unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", name, "--nocapture"])
        .env(CHILD, root.path())
        .stderr(out.try_clone().unwrap())
        .stdout(out)
        .spawn()
        .unwrap();
    let began = Instant::now();
    let end = loop {
        if let Some(end) = child.try_wait().unwrap() {
            break Some(end);
        }
        if began.elapsed() > LIMIT {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let said = String::from_utf8_lossy(&std::fs::read(&said).unwrap()).into_owned();
    assert!(end.is_some_and(|e| e.success()) && said.contains("1 passed"), "{} {end:?}\n{said}", if end.is_none() { "hangs" } else { "failed" });
}

impl Psp {
    fn set(&self, name: &str, value: i32) {
        unsafe { self.lib.get::<unsafe extern "C" fn(i32)>(name.as_bytes()).unwrap()(value) }
    }

    fn state_takes(&self, bytes: usize) {
        unsafe { self.lib.get::<unsafe extern "C" fn(usize)>(b"psp_state_size").unwrap()(bytes) }
    }

    fn calls(&self, entry: i32) -> u32 {
        unsafe { self.lib.get::<unsafe extern "C" fn(i32) -> u32>(b"psp_calls").unwrap()(entry) }
    }

    fn count(&self, name: &str) -> u32 {
        unsafe { self.lib.get::<unsafe extern "C" fn() -> u32>(name.as_bytes()).unwrap()() }
    }

    fn guest(&self) -> u32 {
        self.count("psp_guest")
    }

    /// Nothing that would have hung or crashed the real core, and no byte past the end of a buffer.
    fn unharmed(&self) {
        let short = unsafe { self.lib.get::<unsafe extern "C" fn() -> usize>(b"psp_short_by").unwrap()() };
        assert_eq!((self.count("psp_faults"), self.count("psp_late"), short, self.count("psp_dirty")), (0, 0, 0, 0), "faults, late, short by, dirty");
    }

    fn load(&self) -> Core {
        self.set("psp_start_runs", WAITING);
        Core::load(&self.core, &self.root.join("Game.iso"), &self.root, &self.root, &[]).unwrap()
    }

    /// A game that is played, with nothing to go on from.
    fn playing(&self) -> Core {
        let core = self.load();
        for _ in 0..200 {
            if self.frame(&core).2 == Turn::Opened {
                return core;
            }
        }
        panic!("the game never started");
    }

    /// A refresh of play: its picture and sound, and what it led to.
    fn frame(&self, core: &Core) -> (Option<Frame>, Vec<i16>, Turn) {
        self.now.set(self.now.get() + Duration::from_micros(16_667));
        let (frame, sound, _, _) = core.run(0);
        (frame, sound, core.boot_turn(self.now.get()))
    }

    /// The game runs again after at most the pictures that waited, and then three refreshes are three frames of it, each with
    /// a picture of its own and sound.
    fn goes_on(&self, core: &Core, after: &str) {
        let mut waited = 0;
        while !core.state_ready() {
            assert!(waited < WAITING + 3, "after {after} the game stands still");
            self.frame(core);
            waited += 1;
        }
        let before = self.guest();
        let mut seen = Vec::new();
        for n in 1..=3 {
            let (frame, sound, _) = self.frame(core);
            assert_eq!(self.guest(), before + n, "after {after}, refresh {n}");
            assert!(!sound.is_empty(), "silent after {after}");
            seen.push(picture_hash(&frame.expect("a picture")));
        }
        seen.dedup();
        assert_eq!(seen.len(), 3, "the same picture again after {after}");
    }

    /// Continue and its picture as a session's save leaves them.
    fn keep_a_moment(&self, core: &Core) -> Session {
        let mut session = moments::open(&self.base, &self.root, Rotates::Yes).begin(Duration::ZERO);
        let picture = self.frame(core).0.as_ref().and_then(timeline::encode_png);
        assert!(picture.is_some());
        let boot = core.boot(session.epochs());
        let attempt = session.attempt(&boot).unwrap_or_else(|e| panic!("{e:?}"));
        let state = core.save_state().expect("the game runs");
        assert_eq!(session.save(attempt, &boot, Packed::new(&state, picture).unwrap()).saved(), MomentSaved::Written);
        let auto = slots::auto_path(&self.base);
        assert_eq!(state_file::read(&auto).unwrap(), state);
        assert!(slots::preview_path(&auto).exists());
        session
    }

    /// Every file beside the game's states.
    fn card(&self) -> BTreeMap<PathBuf, Vec<u8>> {
        std::fs::read_dir(self.base.parent().unwrap()).unwrap().map(|e| e.unwrap().path()).map(|p| (p.clone(), std::fs::read(p).unwrap())).collect()
    }

    /// The game ends in order: its thread runs when it is unloaded.
    fn quits(&self, core: Core) {
        assert_eq!(core.calm(), Calm::Proven);
        drop(core);
        assert_eq!(self.calls(UNLOAD), 1);
        self.unharmed();
    }
}

fn guest_of(state: &[u8]) -> u32 {
    u32::from_le_bytes(state[4..8].try_into().unwrap())
}

#[test]
fn a_psp_game_goes_on_after_everything_in_the_pause_menu() {
    psp("a_psp_game_goes_on_after_everything_in_the_pause_menu", |p| {
        let mut core = p.playing();
        p.goes_on(&core, "the start");

        // The menu opens, says what it offers and closes.
        core.boot_rests();
        assert!(core.has_states());
        assert_eq!(core.state_size(), None, "not known before the first save");
        assert_eq!(p.calls(SIZE), 0, "a look at the menu asks the core for nothing");
        p.goes_on(&core, "a pause");

        // Save, play on, load.
        let _session = p.keep_a_moment(&core);
        p.goes_on(&core, "Continue");
        core.boot_rests();
        let saved = core.save_state().expect("a save");
        assert_eq!(core.state_size(), Some(2 * MIB));
        p.goes_on(&core, "Save");
        let far = p.guest();
        core.load_state(&saved).unwrap();
        assert!((guest_of(&saved)..far).contains(&p.guest()), "{} isn't back at {}", p.guest(), guest_of(&saved));
        p.goes_on(&core, "Load");

        // Earlier, after five minutes of play. A state of this size waits for a pause.
        let mut earlier = Timeline::new(Caps { min_free: 0, ..Caps::default() });
        let mut at = Instant::now();
        while !earlier.due() {
            earlier.play(at);
            at += timeline::MAX_GAP;
        }
        let asked = p.calls(SIZE);
        assert_eq!(earlier.moment(false, None, || core.state_size(), 16.7), Moment::Quiet);
        assert_eq!(p.calls(SIZE), asked, "asked for the size alone");
        p.goes_on(&core, "Earlier's look at the size");
        core.boot_rests();
        let picture = p.frame(&core).0;
        let (state, took) = core.save_state_with_serialize_time().expect("a state for Earlier");
        let was = guest_of(&state);
        earlier.submit_state(&p.base, state, picture, took.as_secs_f32() * 1000.0, Moment::Quiet);
        p.goes_on(&core, "Earlier's state");
        earlier.wait();
        let [entry] = &timeline::entries(&p.base)[..] else { panic!("one state in Earlier") };
        for _ in 0..30 {
            p.frame(&core);
        }
        core.load_state(&state_file::read(&entry.path).unwrap()).unwrap();
        assert!((was..was + 20).contains(&p.guest()), "{} isn't back at {was}", p.guest());
        p.goes_on(&core, "a load from Earlier");

        // Run-ahead is switched on: it looks at the core, says no, and the game is played as before.
        let asked = [SIZE, SAVE, LOAD].map(|e| p.calls(e));
        let mut ahead = RunAhead::new();
        ahead.set_core(&p.core, "psp");
        ahead.configure(1);
        ahead.admit(core.has_states(), core.watched(), core.serialization_quirks());
        assert_eq!((ahead.off(), ahead.frames()), (Some(Off::Unsuited), 0));
        assert!(!ahead.step(&mut core, 1, 0, 0, 16.7, |_, _| panic!("a frame ahead")));
        assert_eq!([SIZE, SAVE, LOAD].map(|e| p.calls(e)), asked);
        p.goes_on(&core, "Run-ahead");
        // The quick save and load it is made of leave the game running as well.
        let mut quick = Vec::new();
        assert!(core.save_quick(&mut quick));
        p.goes_on(&core, "a quick save");
        assert!(core.load_quick(&quick));
        p.goes_on(&core, "a quick load");

        p.quits(core);
    });
}

#[test]
fn a_damaged_or_too_large_state_leaves_the_psp_game_running() {
    psp("a_damaged_or_too_large_state_leaves_the_psp_game_running", |p| {
        let core = p.playing();
        let _session = p.keep_a_moment(&core);
        p.goes_on(&core, "Continue");
        let good = core.save_state().unwrap();
        p.goes_on(&core, "Save");
        let card = p.card();

        // What can be told from the file never reaches the core.
        let asked = p.calls(SIZE);
        let mut endless = good.clone();
        endless[..16].copy_from_slice(b"RASTATE\x01MEM \xff\xff\xff\x7f");
        for (what, file) in [("an empty file", vec![]), ("zeros", vec![0; 100]), ("a file that was cut off", good[..1000].to_vec()), ("a section longer than its file", endless), ("a file over the limit", vec![0; state_file::MAX_STATE + 1])] {
            assert!(core.load_state(&file).is_err(), "{what}");
            p.goes_on(&core, what);
        }
        assert_eq!((p.calls(SIZE), p.calls(LOAD)), (asked, 0));

        // One that only the core can refuse.
        let mut other = good.clone();
        other[..4].copy_from_slice(b"NOPE");
        assert!(core.load_state(&other).is_err());
        p.goes_on(&core, "a state the core refused");

        // Larger than the room that is made at first: it still saves and loads.
        p.state_takes(136 * MIB);
        let large = core.save_state().expect("136 MiB");
        assert_eq!(large.len(), 136 * MIB);
        p.goes_on(&core, "a save of 136 MiB");
        core.load_state(&large).unwrap();
        p.goes_on(&core, "a load of 136 MiB");
        drop(large);

        // Larger than any state may be: no save, no load, and the core doesn't wait for either.
        p.state_takes(state_file::MAX_STATE + 1);
        let (saves, loads) = (p.calls(SAVE), p.count("psp_loads"));
        assert!(core.save_state().is_none());
        p.goes_on(&core, "a save that is too large");
        assert!(core.load_state(&good).is_err());
        p.goes_on(&core, "a load into a state that is too large");
        assert_eq!((p.calls(SAVE), p.count("psp_loads")), (saves, loads), "neither reached the core");

        // It wasn't the game: the good one loads as ever, and Continue with its picture is what it was.
        p.state_takes(2 * MIB);
        core.load_state(&good).unwrap();
        p.goes_on(&core, "the good state");
        assert!(p.card() == card, "a file beside the game's states changed");
        assert!(!core.saves_blocked());
        p.quits(core);
    });
}

/// What the two tests above rest on: a player that asked for the size and left it at that, or asked too soon, would show.
#[test]
fn the_stub_shows_a_game_that_was_stopped() {
    psp("the_stub_shows_a_game_that_was_stopped", |p| {
        let size = || unsafe { p.lib.get::<unsafe extern "C" fn() -> usize>(b"retro_serialize_size").unwrap()() };
        let core = p.playing();
        p.goes_on(&core, "the start");
        let before = p.guest();
        assert_eq!(size(), 2 * MIB);
        for _ in 0..30 {
            assert!(p.frame(&core).0.is_some(), "pictures still come");
        }
        assert_eq!((p.guest(), p.count("psp_faults")), (before, 0), "nothing woke it");
        // A load wakes it, also one it refuses.
        let nothing = [0u8; 16];
        assert!(!unsafe { p.lib.get::<unsafe extern "C" fn(*const u8, usize) -> bool>(b"retro_unserialize").unwrap()(nothing.as_ptr(), nothing.len()) });
        for _ in 0..WAITING + 3 {
            p.frame(&core);
        }
        assert!(p.guest() > before);
        p.quits(core);
        // While it still boots, the question alone is the hang.
        let core = p.load();
        p.frame(&core);
        size();
        assert_eq!(p.count("psp_faults"), 1);
        std::mem::forget(core);
    });
}
