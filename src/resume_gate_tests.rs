//! A PSP game's moment against a core that boots as PPSSPP does (`tests/common/psp_boot.c`): its machine has a thread of its
//! own, and a counter that moves only while the game really runs. The callbacks of a loaded core belong to the process
//! ([`LIFE`]), so every case with a core has a process of its own, which also shows a core that never comes back.

use super::*;
use crate::frozen_phone::{start_turn, StartTurn};
use crate::libretro::{Calm, Core, Resume, StartError, VulkanNote};
use crate::moments::{self, Rotates, Session};
use crate::rewind::Captured;
use crate::{slots, state_file};
use std::path::PathBuf;

const MIB: usize = 1 << 20;
const CHILD: &str = "POCKET_PSP_BENCH";

/// The stub's entries, in its order.
#[derive(Clone, Copy, Debug)]
#[allow(dead_code)]
enum Entry {
    Init,
    Load,
    Av,
    Run,
    Size,
    Save,
    Unsave,
    Memory,
    Cheat,
    Reset,
    Unload,
    Deinit,
    Plug,
    Context,
    Destroy,
}

/// One game, its folder and the core's file. The file stays loaded, so its counters outlast an instance of the core.
struct Bench {
    root: PathBuf,
    core: PathBuf,
    lib: libloading::Library,
    base: PathBuf,
}

/// Runs `test` in a process of its own, named as the test that calls this. A child that hangs is a failure.
fn psp(name: &str, test: impl FnOnce(Bench)) {
    psp_as("ppsspp_libretro.so", name, test)
}

fn psp_as(file: &str, name: &str, test: impl FnOnce(Bench)) {
    if let Some(root) = std::env::var_os(CHILD) {
        let root = PathBuf::from(root);
        let core = root.join(file);
        let lib = unsafe { libloading::Library::new(&core).unwrap() };
        // Its thread isn't joined by anybody: the code it runs stays until the process is gone.
        std::mem::forget(unsafe { libloading::Library::new(&core).unwrap() });
        let base = root.join("states/psp/Game");
        std::fs::create_dir_all(base.parent().unwrap()).unwrap();
        return test(Bench { root, core, lib, base });
    }
    let root = tempfile::tempdir().unwrap();
    let source = root.path().join("psp_boot.c");
    std::fs::write(&source, include_str!("../tests/common/psp_boot.c")).unwrap();
    std::fs::write(root.path().join("Game.iso"), b"game").unwrap();
    let built = std::process::Command::new("cc").args(["-shared", "-fPIC", "-o"]).arg(root.path().join(file)).arg(&source).arg("-lpthread").output().expect("a C compiler (cc)");
    assert!(built.status.success(), "cc: {}", String::from_utf8_lossy(&built.stderr));
    let (out, err) = (root.path().join("out"), root.path().join("err"));
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", &format!("resume_gate::tests::{name}"), "--nocapture"])
        .env(CHILD, root.path())
        .stdout(std::fs::File::create(&out).unwrap())
        .stderr(std::fs::File::create(&err).unwrap())
        .spawn()
        .unwrap();
    let began = Instant::now();
    let end = loop {
        if let Some(end) = child.try_wait().unwrap() {
            break Some(end);
        }
        if began.elapsed() > Duration::from_secs(60) {
            let _ = child.kill();
            let _ = child.wait();
            break None;
        }
        std::thread::sleep(Duration::from_millis(10));
    };
    let said = format!("{}\n{}", std::fs::read_to_string(&out).unwrap_or_default(), std::fs::read_to_string(&err).unwrap_or_default());
    assert!(end.is_some_and(|e| e.success()) && said.contains("1 passed"), "{end:?}\n{said}");
}

impl Bench {
    fn set(&self, name: &str, value: i32) {
        unsafe { self.lib.get::<unsafe extern "C" fn(i32)>(name.as_bytes()).unwrap()(value) }
    }

    fn measures(&self, size: usize) {
        unsafe { self.lib.get::<unsafe extern "C" fn(usize)>(b"psp_state_size").unwrap()(size) }
    }

    fn ends(&self, at: Entry, nth: i32, thread: bool) {
        unsafe { self.lib.get::<unsafe extern "C" fn(i32, i32, i32)>(b"psp_ends").unwrap()(at as i32, nth, thread as i32) }
    }

    fn calls(&self, of: Entry) -> u32 {
        unsafe { self.lib.get::<unsafe extern "C" fn(i32) -> u32>(b"psp_calls").unwrap()(of as i32) }
    }

    fn count(&self, name: &str) -> u32 {
        unsafe { self.lib.get::<unsafe extern "C" fn() -> u32>(name.as_bytes()).unwrap()() }
    }

    fn bytes(&self, name: &str) -> usize {
        unsafe { self.lib.get::<unsafe extern "C" fn() -> usize>(name.as_bytes()).unwrap()() }
    }

    fn guest(&self) -> u32 {
        self.count("psp_guest")
    }

    /// Nothing the real core wouldn't have survived, and no buffer that was too short for it.
    fn unharmed(&self) {
        assert_eq!((self.count("psp_faults"), self.count("psp_late"), self.bytes("psp_short_by"), self.count("psp_dirty")), (0, 0, 0, 0), "faults, late, short by, dirty");
    }

    fn auto(&self) -> PathBuf {
        slots::auto_path(&self.base)
    }

    fn session(&self) -> Session {
        moments::open(&self.base, &self.root, Rotates::No).begin(Duration::ZERO)
    }

    fn core(&self) -> Core {
        Core::load(&self.core, &self.root.join("Game.iso"), &self.root, &self.root, &[]).unwrap()
    }

    fn start_error(&self) -> StartError {
        let layers = Default::default();
        match Core::start(&self.core, &self.root.join("Game.iso"), &self.root, &self.root, &layers, &[]) {
            Ok(_) => panic!("the game started"),
            Err(e) => e,
        }
    }

    /// A game whose core runs, with nothing to go on from.
    fn running(&self) -> Core {
        let core = self.core();
        let mut now = Instant::now();
        for _ in 0..200 {
            let turn = frame(&core, &mut now);
            if turn == Turn::Opened {
                return core;
            }
        }
        panic!("the core never said that it runs");
    }
}

/// A moment as the stub writes it, `guest` frames in.
fn moment(guest: u32, len: usize) -> Vec<u8> {
    let mut raw = vec![7u8; len];
    raw[..4].copy_from_slice(b"PSPS");
    raw[4..8].copy_from_slice(&guest.to_le_bytes());
    raw[8..16].copy_from_slice(&(len as u64).to_le_bytes());
    raw
}

/// A frame of the history that Rewind and Earlier keep, with room for `limit` bytes a state.
fn budget(core: &Core, limit: usize) -> Captured {
    core.capture_rewind(&mut crate::rewind::Rewind::new(64 * MIB, 8), &mut Vec::new(), limit)
}

fn guest_of(raw: &[u8]) -> u32 {
    u32::from_le_bytes(raw[4..8].try_into().unwrap())
}

/// One frame of a game that is played, a sixtieth of a second later.
fn frame(core: &Core, now: &mut Instant) -> Turn {
    *now += Duration::from_micros(16_667);
    let _ = core.run(0);
    core.boot_turn(*now)
}

/// Plays until the start is decided, as the players do. The resume's answer, and how many runs it took.
fn starts(core: &mut Core, session: &mut Session) -> (Resume, u32) {
    let boot = core.boot(session.epochs());
    let mut now = Instant::now();
    for n in 1..8000 {
        match frame(core, &mut now) {
            Turn::Going => {}
            Turn::Opened => match core.resume(session, &boot) {
                Resume::Handed => {}
                decided => return (decided, n),
            },
            Turn::Settled => return (core.settle(session), n),
            Turn::TimedOut { handed: true } => return (core.give_up_moment(session), n),
            Turn::TimedOut { handed: false } => return (core.resume(session, &boot), n),
            Turn::Died => return (Resume::NotReady, n),
        }
    }
    panic!("the start was never decided");
}

// ---- The proof, without a core --------------------------------------------------------------------------------------

/// A life of its own, with its first instance.
fn life() -> (&'static Life, u64) {
    let life: &'static Life = Box::leak(Box::new(Life::new()));
    let n = life.begin();
    (life, n)
}

fn plays(life: &Life, sound: usize, asks: bool) {
    life.run();
    if asks {
        life.asked_for_options();
    }
    life.sound(sound);
}

#[test]
fn only_sound_made_after_the_wake_shows_a_running_thread() {
    let (life, n) = life();
    let gate = Gate::new(life, n);
    let now = Instant::now();
    // Pictures, however many: they aren't even looked at. Empty fetches show nothing either.
    for _ in 0..100 {
        plays(life, 0, true);
    }
    assert!(!gate.running());
    assert_eq!(gate.turn(now), Turn::Going);
    plays(life, 800, true);
    assert!(gate.running());
    assert_eq!(gate.turn(now), Turn::Opened);
    // Woken: what lay in the buffer is no proof, also when it is fetched in several pieces of one run.
    life.woken();
    assert!(!gate.running());
    life.run();
    for _ in 0..3 {
        life.sound(64);
    }
    assert!(!gate.running(), "old sound in pieces");
    plays(life, 800, false);
    assert!(gate.running());
}

#[test]
fn sound_alone_and_the_question_alone_open_nothing() {
    let (life, n) = life();
    let gate = Gate::new(life, n);
    let now = Instant::now();
    // While loading every core asks for its options.
    life.asked_for_options();
    for _ in 0..10 {
        plays(life, 800, false);
    }
    assert!(gate.running());
    assert_eq!((gate.turn(now), gate.open()), (Turn::Going, false), "sound without the question");
    life.asked_for_options();
    assert_eq!((gate.turn(now), gate.open()), (Turn::Opened, true));
    assert_eq!(gate.turn(now), Turn::Going, "said once");
}

#[test]
fn a_boot_ends_after_a_minute_that_was_really_played() {
    for (seconds, over) in [(59u64, false), (60, true)] {
        let (life, n) = life();
        let gate = Gate::new(life, n);
        let epochs = Epochs::default();
        let boot = CoreBoot::new(Some(Arc::new(Gate::new(life, n))), &epochs);
        assert_eq!(boot.state(), BootState::Waiting);
        let mut now = Instant::now();
        assert_eq!(gate.turn(now), Turn::Going);
        for s in 0..seconds {
            // Ten minutes in the pocket after every second of it.
            gate.rest();
            now += Duration::from_secs(600);
            assert_eq!(gate.turn(now), Turn::Going, "a pause counted, second {s}");
            now += Duration::from_secs(1);
            let turn = gate.turn(now);
            assert_eq!(turn, if over && s + 1 == seconds { Turn::TimedOut { handed: false } } else { Turn::Going }, "second {s} of {seconds}");
        }
        assert_eq!(gate.open(), over);
    }
}

#[test]
fn what_was_allowed_before_a_change_holds_no_longer() {
    let (life, n) = life();
    let gate = Arc::new(Gate::new(life, n));
    let epochs = Epochs::default();
    let boot = CoreBoot::new(Some(gate.clone()), &epochs);
    plays(life, 0, true);
    plays(life, 800, true);
    assert_eq!(gate.turn(Instant::now()), Turn::Opened);
    let BootState::Ready(cleared) = boot.state() else { panic!("{:?}", boot.state()) };
    assert!(cleared.holds(&epochs));
    gate.hand_over();
    assert!(!cleared.holds(&epochs), "a moment is on its way");
    assert_eq!(boot.state(), BootState::Waiting);
    gate.reopen();
    let BootState::Ready(cleared) = boot.state() else { panic!("{:?}", boot.state()) };
    life.end();
    assert_eq!(gate.turn(Instant::now()), Turn::Died);
    assert!(!cleared.holds(&epochs));
    assert_eq!(boot.state(), BootState::Dead);
    // It stays over: another question, more sound and a new look don't bring it back. The next instance lives.
    plays(life, 800, true);
    plays(life, 800, true);
    assert!(gate.ended() && !gate.running());
    let next = life.begin();
    assert!(gate.ended() || !gate.running(), "the old instance never runs again");
    assert!(!Gate::new(life, next).ended());
}

#[test]
fn a_late_start_can_be_saved_once_it_is_known_to_run() {
    let (life, n) = life();
    let gate = Arc::new(Gate::new(life, n));
    let boot = CoreBoot::new(Some(gate.clone()), &Epochs::default());
    let now = Instant::now();
    gate.turn(now);
    assert_eq!(gate.turn(now + BOOT_LIMIT), Turn::TimedOut { handed: false });
    assert_eq!(boot.state(), BootState::TimedOut(None));
    plays(life, 0, false);
    plays(life, 800, false);
    assert_eq!(gate.turn(now + BOOT_LIMIT), Turn::Going);
    assert!(matches!(boot.state(), BootState::TimedOut(Some(_))));
}

// ---- A game's start -------------------------------------------------------------------------------------------------

#[test]
fn a_moment_reaches_the_core_once_and_only_when_it_runs() {
    psp("a_moment_reaches_the_core_once_and_only_when_it_runs", |b| {
        b.set("psp_asks_early", 1);
        b.set("psp_start_runs", 4);
        state_file::lay_out(&b.auto(), &moment(5000, 2 * MIB)).unwrap();
        let (mut core, mut session) = (b.core(), b.session());
        let mut heard = 0;
        let boot = core.boot(session.epochs());
        let mut now = Instant::now();
        let mut handed = false;
        let mut settled = false;
        for _ in 0..200 {
            now += Duration::from_millis(16);
            let (_, sound, _, _) = core.run(0);
            if !settled {
                heard += sound.len();
                assert!(session.attempt(&boot).is_err() || handed, "a save before the core runs");
            }
            match core.boot_turn(now) {
                Turn::Opened => {
                    assert_eq!((b.calls(Entry::Size), b.calls(Entry::Save), b.calls(Entry::Unsave)), (0, 0, 0));
                    assert_eq!(core.resume(&mut session, &boot), Resume::Handed);
                    assert!(!core.may_report() && !core.state_ready());
                    handed = true;
                }
                Turn::Settled => {
                    assert_eq!(core.settle(&mut session), Resume::Resumed);
                    settled = true;
                }
                Turn::Going => {}
                other => panic!("{other:?}"),
            }
        }
        assert!(settled);
        assert_eq!(heard, 0, "sound from before the moment");
        assert_eq!((b.calls(Entry::Unsave), b.count("psp_loads")), (1, 1));
        assert!(b.count("psp_first_load") > 34, "handed over in run {}", b.count("psp_first_load"));
        assert!((5001..5300).contains(&b.guest()), "{}", b.guest());
        b.unharmed();
    });
}

/// The library's name with `lib` in front, as some systems have it, is the same core.
#[test]
fn the_rule_goes_by_the_core_and_only_for_it() {
    psp_as("libppsspp_libretro.so", "the_rule_goes_by_the_core_and_only_for_it", |b| {
        assert!(b.core().watched());
    });
}

#[test]
fn another_core_has_its_moment_at_once() {
    psp_as("other_libretro.so", "another_core_has_its_moment_at_once", |b| {
        b.set("psp_boot_runs", 1);
        state_file::lay_out(&b.auto(), &moment(5000, 2 * MIB)).unwrap();
        let (mut core, mut session) = (b.core(), b.session());
        assert!(!core.watched());
        for _ in 0..3 {
            let _ = core.run(0);
        }
        let boot = core.boot(session.epochs());
        assert_eq!(core.boot_turn(Instant::now()), Turn::Going);
        assert_eq!(core.resume(&mut session, &boot), Resume::Resumed);
        assert!(core.may_report() && core.state_ready());
    });
}

#[test]
fn a_core_that_never_runs_keeps_the_moment_for_another_day() {
    psp("a_core_that_never_runs_keeps_the_moment_for_another_day", |b| {
        b.set("psp_never_asks", 1);
        let was = moment(5000, 2 * MIB);
        state_file::lay_out(&b.auto(), &was).unwrap();
        let (mut core, mut session) = (b.core(), b.session());
        let (decided, runs) = starts(&mut core, &mut session);
        assert_eq!(decided, Resume::Failed);
        assert!((3500..3700).contains(&runs), "a minute of frames, {runs}");
        assert_eq!(b.count("psp_loads"), 0, "loaded into a game that is played");
        // The older moment lies somewhere safe, and what is played from here is saved.
        let boot = core.boot(session.epochs());
        let attempt = session.attempt(&boot).unwrap_or_else(|e| panic!("{e:?}"));
        let state = core.save_state().expect("the core runs");
        assert!(session.save(attempt, &boot, moments::Packed::new(&state, None).unwrap()).saved() == MomentSaved::Written);
        assert_eq!(state_file::read(&b.auto()).unwrap(), state);
        let kept = std::fs::read_dir(b.base.parent().unwrap()).unwrap().flatten().filter(|e| state_file::read(&e.path()).is_ok_and(|raw| raw == was)).count();
        assert_eq!(kept, 1, "the moment from before");
        b.unharmed();
    });
}

/// It said yes and the game never ran on: what is in the core is neither the game nor the moment.
#[test]
fn a_yes_that_leads_to_nothing_asks_for_a_new_instance() {
    psp("a_yes_that_leads_to_nothing_asks_for_a_new_instance", |b| {
        b.set("psp_drops", 1);
        state_file::lay_out(&b.auto(), &moment(5000, 2 * MIB)).unwrap();
        let (mut core, mut session) = (b.core(), b.session());
        assert_eq!(starts(&mut core, &mut session).0, Resume::Failed);
        assert!(core.needs_fresh() && core.saves_blocked());
        assert!(core.save_state().is_none() && core.write_sram().is_err());
        assert!(!b.auto().exists(), "the refused moment isn't the next start's");
        assert_eq!((b.calls(Entry::Reset), b.count("psp_loads")), (0, 1));
        b.unharmed();
    });
}

#[test]
fn a_refusal_that_left_something_behind_asks_for_a_new_instance() {
    psp("a_refusal_that_left_something_behind_asks_for_a_new_instance", |b| {
        unsafe { b.lib.get::<unsafe extern "C" fn(usize)>(b"psp_sram").unwrap()(32) };
        b.set("psp_refuses", 1);
        let battery = b.root.join("Game.srm");
        std::fs::write(&battery, [42u8; 32]).unwrap();
        state_file::lay_out(&b.auto(), &moment(5000, 2 * MIB)).unwrap();
        let (mut core, mut session) = (b.core(), b.session());
        assert_eq!(starts(&mut core, &mut session).0, Resume::Failed);
        assert!(core.needs_fresh());
        let _ = core.calm();
        drop(core);
        assert_eq!(std::fs::read(&battery).unwrap(), [42u8; 32], "the battery save of a moment that was refused");
        assert_eq!(b.calls(Entry::Reset), 0);
    });
}

// ---- Android's player ------------------------------------------------------------------------------------------------

/// `n` frames as Android's player runs them, and what each decided, with the frame it was in.
fn phone(core: &mut Core, session: &mut Session, due: &mut bool, n: u32) -> Vec<(StartTurn, u32)> {
    let mut now = Instant::now();
    let mut said = Vec::new();
    for n in 1..=n {
        now += Duration::from_millis(16);
        core.run(0);
        match start_turn(core, session, due, now) {
            StartTurn::Going => {}
            StartTurn::Died => {
                said.push((StartTurn::Died, n));
                break;
            }
            turn => said.push((turn, n)),
        }
    }
    said
}

/// The moment goes in once, when the game runs, and what became of it is said once. A start without one says nothing at all.
#[test]
fn the_phones_start_hands_the_moment_over_once() {
    psp("the_phones_start_hands_the_moment_over_once", |b| {
        b.set("psp_asks_early", 1);
        b.set("psp_start_runs", 4);
        state_file::lay_out(&b.auto(), &moment(5000, 2 * MIB)).unwrap();
        let (mut core, mut session, mut due) = (b.core(), b.session(), true);
        let said = phone(&mut core, &mut session, &mut due, 300);
        assert!(matches!(said[..], [(StartTurn::Decided(Resume::Resumed), _)]), "{said:?}");
        assert!(!due && core.may_report());
        assert_eq!((b.calls(Entry::Unsave), b.count("psp_loads")), (1, 1));
        assert!((5001..5400).contains(&b.guest()), "{}", b.guest());
        b.unharmed();
    });
}

#[test]
fn the_phones_start_without_a_moment_only_waits_for_the_core() {
    psp("the_phones_start_without_a_moment_only_waits_for_the_core", |b| {
        b.set("psp_start_runs", 4);
        let (mut core, mut session, mut due) = (b.core(), b.session(), false);
        assert_eq!(phone(&mut core, &mut session, &mut due, 300), []);
        assert!(core.may_report());
        assert_eq!((b.calls(Entry::Size), b.calls(Entry::Unsave)), (0, 0));
        b.unharmed();
    });
}

/// A refused moment leaves a new instance under the same lock, which plays from the start; the refused one lies safe.
#[test]
fn the_phones_game_goes_on_in_a_new_instance_after_a_refusal() {
    psp("the_phones_game_goes_on_in_a_new_instance_after_a_refusal", |b| {
        b.set("psp_refuses", 1);
        let was = moment(5000, 2 * MIB);
        state_file::lay_out(&b.auto(), &was).unwrap();
        let (mut core, mut session, mut due) = (b.core(), b.session(), true);
        let said = phone(&mut core, &mut session, &mut due, 400);
        assert!(matches!(said[..], [(StartTurn::Decided(Resume::Failed), _)]), "{said:?}");
        assert!(core.needs_fresh() && core.save_state().is_none());
        assert_eq!(core.calm(), Calm::Proven);
        let _ = session.set_all_aside();
        session.epochs().raise();
        drop(core);
        assert_eq!((b.calls(Entry::Unload), b.calls(Entry::Deinit)), (1, 1));
        let mut core = b.core();
        assert_eq!(phone(&mut core, &mut session, &mut due, 300), []);
        assert!(core.may_report() && b.guest() < 1000, "{}", b.guest());
        assert_eq!((b.calls(Entry::Reset), b.count("psp_loads")), (0, 1), "loaded once, before the core refused it");
        assert!(!b.auto().exists());
        let kept = std::fs::read_dir(b.base.parent().unwrap()).unwrap().flatten().filter(|e| state_file::read(&e.path()).is_ok_and(|raw| raw == was)).count();
        assert_eq!(kept, 1, "the refused moment");
        b.unharmed();
    });
}

/// The core ends itself while it boots: said once, and everything on the card is as it was.
#[test]
fn a_core_that_ends_itself_on_the_phone_leaves_the_card_alone() {
    psp("a_core_that_ends_itself_on_the_phone_leaves_the_card_alone", |b| {
        let was = moment(5000, 2 * MIB);
        state_file::lay_out(&b.auto(), &was).unwrap();
        b.ends(Entry::Run, 3, false);
        let (mut core, mut session, mut due) = (b.core(), b.session(), true);
        let said = phone(&mut core, &mut session, &mut due, 300);
        assert!(matches!(said[..], [(StartTurn::Died, _)]), "{said:?}");
        assert_eq!(core.calm(), Calm::Dead);
        assert_eq!(state_file::read(&b.auto()).unwrap(), was);
        assert_eq!((b.calls(Entry::Size), b.calls(Entry::Unsave), b.count("psp_loads")), (0, 0, 0));
    });
}

// ---- Asking for a state ---------------------------------------------------------------------------------------------

#[test]
fn nothing_measures_without_the_save_or_load_it_is_for() {
    psp("nothing_measures_without_the_save_or_load_it_is_for", |b| {
        let core = b.running();
        let sizes = || b.calls(Entry::Size);
        assert!(core.has_states());
        assert_eq!((core.state_size(), sizes()), (None, 0), "a look at the menu");
        for damaged in [vec![], vec![0u8; 100], b"RASTATE\x01MEM \xff\xff\xff\x7f".to_vec()] {
            assert!(core.load_state(&damaged).is_err());
        }
        assert_eq!(sizes(), 0, "measured before the file was looked at");
        let mut now = Instant::now();
        let goes_on = |now: &mut Instant| {
            let before = b.guest();
            for _ in 0..4 {
                frame(&core, now);
            }
            assert!(b.guest() >= before + 3, "the game stands still: {before} → {}", b.guest());
        };
        let raw = core.save_state().unwrap();
        assert_eq!((sizes(), raw.len(), core.state_size()), (1, 2 * MIB, Some(2 * MIB)));
        goes_on(&mut now);
        core.load_state(&raw).unwrap();
        assert_eq!(sizes(), 2);
        goes_on(&mut now);
        // A history whose budget is smaller: the core is measured, saves, and goes on.
        assert!(matches!(budget(&core, MIB), Captured::TooLarge(n) if n == 2 * MIB));
        assert_eq!((sizes(), b.calls(Entry::Save)), (3, 2));
        goes_on(&mut now);
        assert!(matches!(budget(&core, 4 * MIB), Captured::State));
        // Right after it nobody knows yet that the thread runs: in play that is no save, never a frame in between.
        let runs = b.calls(Entry::Run);
        assert!(matches!(budget(&core, 4 * MIB), Captured::Refused));
        assert_eq!((sizes(), b.calls(Entry::Run)), (4, runs));
        goes_on(&mut now);
        b.unharmed();
    });
}

#[test]
fn room_is_found_before_the_core_is_measured() {
    psp("room_is_found_before_the_core_is_measured", |b| {
        let mut now = Instant::now();
        let core = b.running();
        let plays_on = |now: &mut Instant| {
            let before = b.guest();
            for _ in 0..4 {
                frame(&core, now);
            }
            assert!(b.guest() >= before + 3, "stands still at {before}");
        };
        // Larger than what is put by at first, and as large as a state may be.
        for size in [136 * MIB, 256 * MIB] {
            b.measures(size);
            let raw = core.save_state().unwrap_or_else(|| panic!("{} MiB", size / MIB));
            assert_eq!(raw.len(), size);
            plays_on(&mut now);
            let at = guest_of(&raw);
            core.load_state(&raw).unwrap();
            assert_eq!(b.bytes("psp_last_len"), size);
            assert!(b.guest() >= at && b.guest() < at + 40, "{at} → {}", b.guest());
            plays_on(&mut now);
        }
        // Larger than any state may be: woken with a few zeros, once, and never asked to save.
        let saves = b.calls(Entry::Save);
        b.measures(256 * MIB + 1);
        assert!(core.save_state().is_none());
        assert_eq!((b.calls(Entry::Save), b.count("psp_wakes")), (saves, 1));
        plays_on(&mut now);
        // A machine without the memory for it: the same.
        b.measures(136 * MIB);
        crate::libretro::room_for_tests(130 * MIB);
        assert!(core.save_state().is_none());
        assert_eq!((b.calls(Entry::Save), b.count("psp_wakes")), (saves, 2));
        plays_on(&mut now);
        // Not even for the first look: the core isn't asked at all.
        crate::libretro::room_for_tests(100 * MIB);
        let sizes = b.calls(Entry::Size);
        assert!(core.save_state().is_none());
        assert_eq!(b.calls(Entry::Size), sizes);
        crate::libretro::room_for_tests(usize::MAX);
        b.unharmed();
        assert!(!core.saves_blocked());
        // A core that takes the zeros for a state has lost its game: nothing of it is saved.
        b.set("psp_takes_zeros", 1);
        b.measures(256 * MIB + 1);
        plays_on(&mut now);
        assert!(core.save_state().is_none());
        assert!(core.needs_fresh() && core.saves_blocked());
    });
}

#[test]
fn a_moment_without_graphics_counts_only_after_they_are_there() {
    psp("a_moment_without_graphics_counts_only_after_they_are_there", |b| {
        b.set("psp_no_graphics", 1);
        state_file::lay_out(&b.auto(), &moment(5000, 2 * MIB)).unwrap();
        let (mut core, mut session) = (b.core(), b.session());
        let boot = core.boot(session.epochs());
        let mut now = Instant::now();
        while frame(&core, &mut now) != Turn::Opened {}
        assert_eq!(core.resume(&mut session, &boot), Resume::Handed);
        assert_eq!(b.bytes("psp_last_len"), 128 * MIB);
        // The first sign of life isn't enough: the core is asked for a state of its own once.
        b.set("psp_no_graphics", 0);
        let mut turns = Vec::new();
        for _ in 0..20 {
            turns.push(frame(&core, &mut now));
        }
        assert_eq!(turns.iter().filter(|t| **t == Turn::Settled).count(), 1, "{turns:?}");
        assert_eq!((b.calls(Entry::Save), core.state_size()), (1, Some(2 * MIB)));
        assert_eq!(core.settle(&mut session), Resume::Resumed);
        b.unharmed();
    });
}

#[test]
fn a_moment_whose_graphics_never_come_is_given_up() {
    psp("a_moment_whose_graphics_never_come_is_given_up", |b| {
        b.set("psp_no_graphics", 1);
        state_file::lay_out(&b.auto(), &moment(5000, 2 * MIB)).unwrap();
        let (mut core, mut session) = (b.core(), b.session());
        assert_eq!(starts(&mut core, &mut session).0, Resume::Failed);
        assert!(core.needs_fresh());
        assert_eq!(b.calls(Entry::Save), 1);
    });
}

/// The state is out of the core; putting it on the card needs no more of it, though the core has yet to run on.
#[test]
fn a_state_that_was_taken_can_be_published_while_the_core_wakes() {
    psp("a_state_that_was_taken_can_be_published_while_the_core_wakes", |b| {
        let core = b.running();
        let mut session = b.session();
        let boot = core.boot(session.epochs());
        let attempt = session.attempt(&boot).unwrap_or_else(|e| panic!("{e:?}"));
        let state = core.save_state().unwrap();
        assert!(!core.state_ready());
        assert_eq!(session.save(attempt, &boot, moments::Packed::new(&state, None).unwrap()).saved(), MomentSaved::Written);
        assert_eq!(state_file::read(&b.auto()).unwrap(), state);
    });
}

// ---- A core that ends itself ------------------------------------------------------------------------------------------

#[test]
fn command_seven_ends_every_core_call() {
    psp("command_seven_ends_every_core_call", |b| {
        // While it loads: the caller has to end the process, and nothing in the core is called any more.
        for (at, thread) in [(Entry::Init, false), (Entry::Load, false), (Entry::Load, true), (Entry::Av, false)] {
            b.ends(at, 1, thread);
            let unloads = (b.calls(Entry::Unload), b.calls(Entry::Deinit));
            let av = b.calls(Entry::Av);
            assert!(matches!(b.start_error(), StartError::Abandoned { note: VulkanNote::None, .. }), "{at:?}");
            assert_eq!((b.count("psp_late"), (b.calls(Entry::Unload), b.calls(Entry::Deinit))), (0, unloads), "{at:?}");
            assert_eq!(b.calls(Entry::Av), av + matches!(at, Entry::Av) as u32, "{at:?}");
        }
        // In play, in every call the player makes.
        for (at, thread) in [(Entry::Run, false), (Entry::Run, true), (Entry::Size, false), (Entry::Save, false), (Entry::Unsave, false), (Entry::Memory, false), (Entry::Plug, false)] {
            let mut core = b.running();
            let raw = moment(77, 2 * MIB);
            b.ends(at, 1, thread);
            for _ in 0..2 {
                let _ = core.run(0);
                core.set_cheats(&["CODE".into(), "MORE".into()]);
                let _ = core.use_analog_pad();
                let _ = core.save_state();
                let _ = core.load_state(&raw);
                let _ = core.write_sram();
                let _ = core.disc();
                core.restart();
            }
            assert!(core.ended(), "{at:?}");
            assert_eq!(core.calm(), Calm::Dead);
            assert_eq!(core.boot(&Epochs::default()).state(), BootState::Dead);
            let (unloads, deinits) = (b.calls(Entry::Unload), b.calls(Entry::Deinit));
            drop(core);
            assert_eq!((b.count("psp_late"), b.calls(Entry::Unload), b.calls(Entry::Deinit)), (0, unloads, deinits), "{at:?} from another thread: {thread}");
        }
        assert_eq!(b.calls(Entry::Cheat), 0, "a core that isn't on the list for codes is never called for them (`libretro::psp_cheat_tests` has one that is)");
        // In one of the frames that calm it down.
        for nth in 1..=3 {
            let core = b.running();
            b.set("psp_start_runs", 5);
            core.save_state().unwrap();
            b.ends(Entry::Run, nth, false);
            assert_eq!(core.calm(), Calm::Dead);
            drop(core);
            b.set("psp_start_runs", 0);
            assert_eq!(b.count("psp_late"), 0, "frame {nth}");
        }
        assert_eq!(b.count("psp_faults"), 0);
    });
}

#[test]
fn a_game_that_does_not_load_leaves_its_core_alone() {
    psp("a_game_that_does_not_load_leaves_its_core_alone", |b| {
        for how in [1, 2] {
            b.set("psp_load_fails", how);
            assert!(matches!(b.start_error(), StartError::Abandoned { .. }));
            // Its loader still works in the library.
            let ticks = b.count("ticks_seen");
            std::thread::sleep(Duration::from_millis(50));
            assert!(b.count("ticks_seen") > ticks);
            assert_eq!((b.calls(Entry::Unload), b.calls(Entry::Deinit)), (0, 0));
        }
    });
}

// ---- The end --------------------------------------------------------------------------------------------------------

/// Whatever came last, and however long the core takes to start again: it is unloaded once, in order, or not at all.
#[test]
fn a_core_is_unloaded_only_when_it_is_known_to_run() {
    psp("a_core_is_unloaded_only_when_it_is_known_to_run", |b| {
        let raw = moment(400, 2 * MIB);
        for start_runs in [0, 3, 100] {
            for last in 0..4 {
                for after in 0..=8 {
                    let core = b.running();
                    b.set("psp_start_runs", start_runs);
                    b.set("psp_refuses", (last == 2) as i32);
                    match last {
                        0 => {}
                        1 => drop(core.save_state().unwrap()),
                        // Loaded or refused, without the frames that `load_state` runs on success.
                        _ => drop(core.load_state(&raw)),
                    }
                    let mut now = Instant::now();
                    for _ in 0..after {
                        frame(&core, &mut now);
                    }
                    let unloads = b.calls(Entry::Unload);
                    assert_eq!(core.calm(), Calm::Proven);
                    drop(core);
                    assert_eq!(b.calls(Entry::Unload), unloads + 1, "{start_runs} {last} {after}");
                    b.set("psp_start_runs", 0);
                    b.set("psp_refuses", 0);
                    b.unharmed();
                }
            }
        }
        // Nobody calmed it down, it gives no sign, or its context is gone: nothing of it is taken down.
        for case in 0..3 {
            let core = b.running();
            drop(core.save_state().unwrap());
            let unloads = b.calls(Entry::Unload);
            match case {
                0 => {}
                1 => {
                    b.set("psp_no_sound", 1);
                    let began = Instant::now();
                    assert_eq!(core.calm(), Calm::Stuck);
                    assert!((Duration::from_secs(2)..Duration::from_secs(4)).contains(&began.elapsed()), "{:?}", began.elapsed());
                }
                _ => {
                    core.lose_context();
                    assert_eq!(core.calm(), Calm::Stuck);
                }
            }
            drop(core);
            assert_eq!((b.calls(Entry::Unload), b.calls(Entry::Deinit)), (unloads, unloads), "case {case}");
            b.set("psp_no_sound", 0);
        }
        b.unharmed();
    });
}

/// A frame that never comes back while the core is calmed down: the process ends by itself, without the core's exit handlers.
#[test]
fn a_frame_that_never_comes_back_ends_the_process() {
    if std::env::var_os(CHILD).is_none() {
        let name = "a_frame_that_never_comes_back_ends_the_process";
        let began = Instant::now();
        let failed = std::panic::catch_unwind(|| psp(name, |_| ())).expect_err("the child ended before its test was over");
        let said = failed.downcast_ref::<String>().unwrap();
        assert!(said.contains("doesn't come back from a frame") && !said.contains("went on"), "{said}");
        assert!(began.elapsed() < Duration::from_secs(40), "{:?}", began.elapsed());
        return;
    }
    psp("", |b| {
        let core = b.running();
        drop(core.save_state().unwrap());
        b.set("psp_hangs", 1);
        let _ = core.calm();
        println!("went on");
    });
}

// ---- Its graphics ------------------------------------------------------------------------------------------------------

#[test]
fn the_first_context_needs_no_proof() {
    psp("the_first_context_needs_no_proof", |b| {
        b.set("psp_gl", 1);
        let core = b.core();
        let first = core.first_context().expect("before the first frame");
        assert!(core.first_context().is_none(), "one for each core");
        let mut resets = 0;
        assert_eq!(first.step(|| 7), Ok(7));
        assert_eq!(first.start(|| resets += 1), Ok(()));
        assert_eq!(resets, 1);
        // Ended while its device was made: what it returned counts for nothing, and its context isn't started.
        let core = b.core();
        let first = core.first_context().unwrap();
        assert_eq!(first.step(|| LIFE.end()), Err(CoreEnded));
        assert_eq!(first.start(|| resets += 1), Err(CoreEnded));
        assert_eq!(resets, 1);
        // Too late after the first frame.
        let core = b.core();
        let _ = core.run(0);
        assert!(core.first_context().is_none());
        assert_eq!(b.count("psp_faults"), 0);
    });
}

#[test]
fn the_stub_writes_what_the_tests_hand_it() {
    psp("the_stub_writes_what_the_tests_hand_it", |b| {
        let core = b.running();
        let raw = core.save_state().unwrap();
        assert_eq!(raw, moment(guest_of(&raw), raw.len()));
    });
}
