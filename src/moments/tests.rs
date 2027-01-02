//! A game's moments with the process ending, the card refusing, or another program writing into the folder at every single
//! step (`owned::steps`), for both players and every state of a core's boot. What a player would notice in each of them: a
//! moment that is gone, or a game that goes on from the wrong one.

use super::*;
use crate::fsutil::owned::steps::record;
use crate::resume_gate::{At, Steered};
use crate::testutil::TestDir;
use std::cell::RefCell;
use std::fs::{self, File};
use std::io::Write;
use std::os::unix::fs::{FileExt, MetadataExt};
use std::rc::Rc;

pub(crate) mod from_outside;
pub(crate) mod locks;

thread_local! {
    static FIXED: RefCell<Option<Volume>> = const { RefCell::new(None) };
}

/// What the card of a test can do, instead of the answer of the one it runs on.
pub(super) fn fixed() -> Option<Volume> {
    FIXED.with(|f| f.borrow().clone())
}

/// For as long as it lives, this thread's card can't rename without replacing.
struct OnFixed;

fn on_fixed(why: Why) -> OnFixed {
    FIXED.with(|f| *f.borrow_mut() = Some(Volume::Fixed(why)));
    OnFixed
}

impl Drop for OnFixed {
    fn drop(&mut self) {
        FIXED.with(|f| f.borrow_mut().take());
    }
}

/// What a core hands over as the moment `name`: all of one length.
fn raw(name: &str) -> Vec<u8> {
    format!("{name:.<300}").into_bytes()
}

fn packed(name: &str) -> Vec<u8> {
    crate::state_file::pack(&raw(name)).unwrap()
}

/// Whether a file with `bytes` brings the moment `name` back.
fn is(bytes: &[u8], name: &str) -> bool {
    bytes == raw(name) || Known::unpack(bytes).is_ok_and(|(_, state)| state == raw(name))
}

struct Card {
    dir: TestDir,
    /// Every file is younger than the one put there before it.
    clock: std::cell::Cell<u64>,
}

impl Card {
    fn new() -> Card {
        let card = Card { dir: TestDir::in_memory("moments"), clock: std::cell::Cell::new(1_600_000_000) };
        fs::create_dir_all(card.dir.join("states")).unwrap();
        // Asked once per mount: not among the steps that are counted.
        assert_eq!(crate::fsutil::owned::volume(&card.dir.join("states")), Volume::Swap);
        card
    }

    fn base(&self) -> PathBuf {
        self.dir.join("states/Game")
    }

    fn family(&self) -> Family {
        Family::of(&self.base())
    }

    fn path(&self, place: Place) -> PathBuf {
        self.family().name(true, place)
    }

    fn auto(&self) -> PathBuf {
        self.path(Place::Auto)
    }

    fn put_bytes(&self, path: &Path, bytes: &[u8]) {
        fs::write(path, bytes).unwrap();
        self.clock.set(self.clock.get() + 100);
        File::options().write(true).open(path).unwrap().set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(self.clock.get())).unwrap();
    }

    fn put(&self, place: Place, name: &str) {
        self.put_bytes(&self.path(place), &packed(name));
    }

    /// Everything in the moments' folder and below: name and content.
    fn files(&self) -> Vec<(String, Vec<u8>)> {
        fn walk(dir: &Path, before: &str, out: &mut Vec<(String, Vec<u8>)>) {
            for e in fs::read_dir(dir).unwrap().flatten() {
                let name = format!("{before}{}", e.file_name().to_string_lossy());
                let kind = e.file_type().unwrap();
                if kind.is_dir() {
                    walk(&e.path(), &format!("{name}/"), out);
                } else if kind.is_file() {
                    out.push((name, fs::read(e.path()).unwrap()));
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.dir.join("states"), "", &mut out);
        out.sort();
        out
    }

    fn has(&self, name: &str) -> bool {
        self.files().iter().any(|(_, b)| is(b, name))
    }

    fn has_bytes(&self, bytes: &[u8]) -> bool {
        self.files().iter().any(|(_, b)| b == bytes)
    }

    fn holds(&self, path: &Path, name: &str) -> bool {
        fs::read(path).is_ok_and(|b| is(&b, name))
    }

    fn kept(&self) -> Vec<Vec<u8>> {
        crate::frozen_phone::kept(&self.base()).iter().map(|p| fs::read(p).unwrap()).collect()
    }

    fn private(&self, kind: Kind) -> PathBuf {
        private_path(&self.auto(), kind).unwrap()
    }

    fn open(&self, rotates: Rotates) -> Session {
        let mut s = open(&self.base(), &self.dir.join("data"), rotates).begin(PREV_WAIT);
        s.arrive();
        s
    }
}

fn new(name: &str) -> Packed {
    Packed::new(&raw(name), Some(format!("picture of {name}").into_bytes())).unwrap()
}

fn save(s: &mut Session, boot: &dyn Boot, name: &str) -> Published {
    let attempt = s.attempt(boot).unwrap();
    s.save(attempt, boot, new(name))
}

/// The core goes on from what the start finds.
fn go_on(s: &mut Session, boot: &dyn Boot) -> Vec<u8> {
    match s.claim(boot) {
        Claim::Ready(m) | Claim::InPlace(m) => {
            s.accepted();
            s.settled_behind();
            m.bytes
        }
        other => panic!("no Continue: {other:?}"),
    }
}

const PLAYERS: [Rotates; 2] = [Rotates::Yes, Rotates::No];

/// The one difference between the two players, as docs/PLATFORMS.md tells it: what a Quit does with the Continue before it.
#[test]
fn only_the_handheld_player_keeps_a_previous_quit() {
    let row: Vec<&str> = include_str!("../../docs/PLATFORMS.md")
        .lines()
        .find(|l| l.starts_with("| Previous quit in Load |"))
        .expect("docs/PLATFORMS.md tells the difference")
        .trim_matches('|')
        .split(" | ")
        .collect();
    for (android, told) in [(false, row[1]), (true, row[2])] {
        let c = Card::new();
        c.put(Place::Auto, "A");
        c.put(Place::Prev, "P");
        let mut s = c.open(Rotates::in_player(android));
        let boot = Steered::new(s.epochs(), At::Ready);
        go_on(&mut s, &boot);
        assert!(matches!(save(&mut s, &boot, "N"), Published::Done), "android: {android}");
        assert!(fs::read(c.path(Place::Prev)).unwrap() == packed(if android { "P" } else { "A" }), "android: {android}");
        assert_eq!(told.contains("keeps the moment before the last Quit"), !android, "{told}");
        assert_eq!(told.contains("an existing file is never touched"), android, "{told}");
    }
}

// ---- Every step -----------------------------------------------------------------------------------------------------

/// What happens at one step.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fault {
    /// The process ends there.
    End,
    /// The card says no, this once.
    Once(i32),
    /// The card takes no change from there on.
    From(i32),
    /// Another program puts its own file under the name the step is about, whether something is there or not.
    Puts,
    /// It adds to the file that is there.
    Adds,
    /// It changes a byte of it: same file, same length, and with `true` the same time.
    Changes(bool),
}

const FAULTS: [Fault; 9] = [
    Fault::End,
    Fault::Once(libc::ENOSPC),
    Fault::Once(libc::EIO),
    Fault::Once(libc::EMFILE),
    Fault::From(libc::EROFS),
    Fault::Puts,
    Fault::Adds,
    Fault::Changes(false),
    Fault::Changes(true),
];

/// The steps that are system calls, and those that change something.
const CALLS: [&str; 17] =
    ["link", "rename_looking", "look", "open", "read", "first_stat", "last_stat", "sync_file", "open_dir", "sync_dir", "sync_fs", "rename", "open_to_empty", "empty", "make_dir", "make", "write"];
const CHANGES: [&str; 10] = ["link", "rename_looking", "sync_file", "sync_dir", "sync_fs", "rename", "empty", "make_dir", "make", "write"];

const THEIRS: &[u8] = b"another program's file";

/// What the other program did.
#[derive(Debug, Default)]
struct Other {
    /// These bytes are its work: a file with exactly them has to be there ever after.
    wrote: Vec<Vec<u8>>,
    /// Files it wrote over. That was not us.
    took: Vec<Vec<u8>>,
    /// The step before which it did.
    at: &'static str,
}

impl Other {
    fn took(&self, name: &str) -> bool {
        self.took.iter().any(|b| is(b, name))
    }

    /// False: there is nothing for it to do at this step.
    fn act(&mut self, fault: Fault, step: &'static str, path: &Path) -> bool {
        let there = match fs::symlink_metadata(path) {
            Ok(m) if m.is_file() => Some(fs::read(path).unwrap()),
            Ok(_) => return false,
            Err(_) => None,
        };
        let theirs = match (fault, &there) {
            (Fault::Puts, _) => {
                let beside = path.with_file_name("theirs.tmp");
                if fs::write(&beside, THEIRS).is_err() {
                    return false;
                }
                fs::rename(&beside, path).unwrap();
                THEIRS.to_vec()
            }
            // After the last look at a file nothing can be promised for what is written into it.
            (Fault::Adds, Some(b)) if step != "empty" => {
                File::options().append(true).open(path).unwrap().write_all(THEIRS).unwrap();
                [b.as_slice(), THEIRS].concat()
            }
            (Fault::Changes(same_time), Some(b)) if !b.is_empty() && step != "empty" && !(same_time && ["after_first_old_block", "last_stat"].contains(&step)) => {
                let time = fs::metadata(path).unwrap().modified().unwrap();
                let at = b.len() / 2;
                let f = File::options().write(true).open(path).unwrap();
                f.write_all_at(&[!b[at]], at as u64).unwrap();
                // Two sessions' saves are never a clock tick apart, here they can be: a later time is one that shows.
                f.set_modified(if same_time { time } else { time + Duration::from_secs(1) }).unwrap();
                let mut b = b.clone();
                b[at] = !b[at];
                b
            }
            _ => return false,
        };
        self.wrote.push(theirs);
        self.at = step;
        self.took.extend(there);
        true
    }
}

/// One session, as a player leads it.
#[derive(Clone, Copy, Debug)]
struct Play {
    rotates: Rotates,
    boot: At,
    /// Whether the core takes the moment it is given.
    takes: bool,
    start: Start,
    saves: &'static [&'static str],
    /// A card that can't rename without replacing: for good, or only during this session.
    fixed: Option<Fixed>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Fixed {
    Always,
    Today,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Start {
    Continue,
    /// From the start: the moment waits until the next Quit.
    Over,
    /// The player's answer to a Continue that can't be protected.
    Without,
}

thread_local! {
    /// How many steps [`at_every_step`] has seen in this run.
    static STEP: std::cell::Cell<usize> = const { std::cell::Cell::new(0) };
}

#[derive(Debug, Default)]
struct Seen {
    given: Vec<Vec<u8>>,
    /// A core got a moment that needs the mark while there was none, after this many steps.
    unmarked: Option<usize>,
    taken: Vec<Vec<u8>>,
    done: Vec<&'static str>,
}

/// `alone`: nobody else writes into the folder.
fn play(card: &Card, p: &Play, seen: &RefCell<Seen>, alone: bool) {
    let _fixed = p.fixed.map(|f| on_fixed(if f == Fixed::Always { Why::Cant("test") } else { Why::Trouble("test".into()) }));
    let mut s = card.open(p.rotates);
    let boot = Steered::new(s.epochs(), p.boot);
    match p.start {
        Start::Over => s.leave(),
        Start::Without => s.without(),
        Start::Continue => {
            if let Claim::Ready(m) | Claim::InPlace(m) = s.claim(&boot) {
                if matches!(m._proof, Proof::Marked(_)) && fs::read(card.family().held()).ok().as_deref() != Some(MARK) {
                    assert!(!alone, "a core got a moment without its mark");
                    seen.borrow_mut().unmarked.get_or_insert(STEP.get());
                }
                seen.borrow_mut().given.push(m.bytes.clone());
                if p.takes {
                    seen.borrow_mut().taken.push(m.bytes);
                    s.accepted();
                } else {
                    s.refuse();
                }
            }
        }
    }
    for name in p.saves {
        let Ok(attempt) = s.attempt(&boot) else { continue };
        if matches!(s.save(attempt, &boot, new(name)), Published::Done) {
            seen.borrow_mut().done.push(name);
        }
    }
}

/// Plays `p` on a card that `set` made, with the moments `start`, once for every step and fault, and then two sessions
/// without any. `set` is a trait object, so that every test shares one compiled copy of this loop.
#[inline(never)]
fn at_every_step(p: Play, set: &dyn Fn(&Card), start: &[&str], least: usize) {
    let undisturbed = Card::new();
    set(&undisturbed);
    let seen = RefCell::default();
    let ((), log) = record(|_, _| None, || play(&undisturbed, &p, &seen, true));
    assert!(log.len() >= least, "{} steps", log.len());
    let mut runs = 0;
    for fault in FAULTS {
        // A card that turns read-only is the same run whichever step before the next one that writes it does so at: one run
        // for each such first refused step, at the earliest of them, where the look at the mark below is strictest.
        let mut refused_from = std::collections::BTreeSet::new();
        for at in 0..log.len() {
            if matches!(fault, Fault::Once(_) | Fault::From(_)) && !CALLS.contains(&log[at].step) {
                continue;
            }
            if matches!(fault, Fault::From(_)) && !refused_from.insert((at..log.len()).find(|i| CHANGES.contains(&log[*i].step))) {
                continue;
            }
            let what = format!("{p:?}\n{fault:?} at step {at}, {} of {}", log[at].step, log[at].path.display());
            let card = Card::new();
            set(&card);
            let seen = RefCell::new(Seen::default());
            let other = Rc::new(RefCell::new(Other::default()));
            let (o, mut n) = (other.clone(), 0);
            STEP.set(0);
            let hook = move |step: &'static str, path: &Path| {
                n += 1;
                STEP.set(n);
                match fault {
                    Fault::From(e) if n > at && CHANGES.contains(&step) => return Some(e),
                    _ if n != at + 1 => {}
                    // Not `panic!`: nothing is printed for it.
                    Fault::End => std::panic::resume_unwind(Box::new("the process ends")),
                    Fault::Once(e) => return Some(e),
                    fault => {
                        o.borrow_mut().act(fault, step, path);
                    }
                }
                None
            };
            let alone = !matches!(fault, Fault::Puts | Fault::Adds | Fault::Changes(_));
            let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| record(hook, || play(&card, &p, &seen, alone))));
            assert_eq!(done.is_err(), fault == Fault::End, "{what}");
            // Another program can take the mark away at any time. What it did before the mark was last read is never missed.
            if let (Ok(((), steps)), Some(given)) = (&done, seen.borrow().unmarked) {
                let held = card.family().held();
                let read = steps[..given].iter().rposition(|e| e.step == "read" && e.path == held);
                assert!(read.is_some_and(|read| read < at), "a core got a moment under a mark that wasn't one any more: {what}");
            }
            let other = other.borrow();
            if !alone && other.wrote.is_empty() {
                continue;
            }
            runs += 1;
            let seen = seen.into_inner();
            let listing = || format!("{what} {}\n{:#?}", other.at, card.files().iter().map(|(n, b)| format!("{n}: {}", String::from_utf8_lossy(&Known::unpack(b).map_or(b.clone(), |(_, s)| s)[..b.len().min(12)]))).collect::<Vec<_>>());

            // What lies there now. An older moment is gone only where a newer one was proven in its place.
            let newer = !seen.done.is_empty() || p.saves.iter().any(|n| card.holds(&card.auto(), n) || other.took(n));
            let previous = [true, false].iter().find_map(|z| fs::read(card.family().name(*z, Place::Prev)).ok()).map(|b| Known::unpack(&b).map_or(b, |(_, s)| s));
            for name in start {
                let may_go = match (*name, p.rotates) {
                    // Also an older one, where the newest couldn't be read.
                    ("A" | "B" | "R", Rotates::No) => newer && (p.start == Start::Over && *name == "B" || seen.taken.contains(&raw(name))),
                    // The Continue the session went on from is Previous quit instead.
                    ("P", Rotates::Yes) => newer && (previous.as_ref().is_some_and(|b| *b == raw("B") || seen.taken.contains(b) || p.start == Start::Over && other.wrote.contains(b)) || other.took("B")),
                    _ => false,
                };
                assert!(may_go || card.has(name) || other.took(name), "{name} is gone: {}", listing());
            }
            if p.rotates == Rotates::No && start.contains(&"P") {
                assert!(card.holds(&card.path(Place::Prev), "P") || other.took("P"), "this player doesn't touch Previous quit: {}", listing());
            }

            // The next two starts, with nothing in their way.
            let after = RefCell::new(Seen::default());
            for saves in [&["N3"], &["N4"]] {
                play(&card, &Play { rotates: p.rotates, boot: At::Ready, takes: true, start: Start::Continue, saves, fixed: None }, &after, alone);
            }
            let after = after.into_inner();
            if alone {
                assert_eq!(after.done, ["N3", "N4"], "{}", listing());
                let order: Vec<_> = std::iter::once("B").chain(p.saves.iter().copied()).collect();
                // The last one that was called saved, or one that is newer.
                let from = seen.done.last().map_or(0, |d| order.iter().position(|n| n == d).unwrap());
                let first = after.given.iter().find(|g| **g != raw("N3"));
                assert!(first.is_none_or(|g| order[from..].iter().any(|n| raw(n) == *g)), "went on from the wrong moment: {}", listing());
                assert!(first.is_some() || seen.done.is_empty(), "a moment that was called saved isn't Continue: {}", listing());
            }
            for name in start {
                // One that no core ever went on from, whatever came of it.
                let went_on = seen.taken.iter().chain(&after.taken).any(|t| *t == raw(name)) || p.start == Start::Over;
                if !went_on && *name != "P" {
                    assert!(card.has(name) || other.took(name), "{name} is gone later: {}", listing());
                }
            }
            for bytes in &other.wrote {
                // Added right between the last look at the length and our own write: ours comes after it.
                let there = card.has_bytes(bytes) || fault == Fault::Adds && card.files().iter().any(|(_, b)| b.starts_with(bytes));
                assert!(there, "what another program wrote is gone: {}", listing());
            }
        }
    }
    println!("{runs} runs, {} steps", log.len());
}

fn both(set: impl Fn(&Card), start: &[&str], p: Play, least: usize) {
    for rotates in PLAYERS {
        at_every_step(Play { rotates, ..p }, &set, start, least);
    }
}

const PLAY: Play = Play { rotates: Rotates::Yes, boot: At::Ready, takes: true, start: Start::Continue, saves: &["N1", "N2"], fixed: None };

#[test]
fn player_cut_after_every_step_with_a_moment_of_a_crash_beside_it() {
    let set = |c: &Card| {
        c.put(Place::Taken, "A");
        c.put(Place::Prev, "P");
        c.put(Place::Auto, "B");
    };
    both(set, &["A", "B", "P"], PLAY, 100);
}

#[test]
fn player_cut_after_every_step_with_a_moment_it_cannot_read() {
    let set = |c: &Card| {
        c.put(Place::Prev, "P");
        let bytes = packed("X");
        c.put_bytes(&c.auto(), &bytes[..bytes.len() - 5]);
    };
    both(&set, &["P"], PLAY, 60);
    // The damaged one itself, after a whole session.
    for rotates in PLAYERS {
        let card = Card::new();
        set(&card);
        let damaged = fs::read(card.auto()).unwrap();
        play(&card, &Play { rotates, ..PLAY }, &RefCell::default(), true);
        assert_eq!(card.kept(), [damaged]);
    }
}

#[test]
fn player_cut_after_every_step_of_an_ordinary_session() {
    let set = |c: &Card| {
        c.put(Place::Prev, "P");
        c.put(Place::Auto, "B");
    };
    both(set, &["B", "P"], PLAY, 100);
}

/// The same on exFAT of Linux 4.9, which can neither rename without replacing nor link.
#[test]
fn player_cut_after_every_step_on_old_exfat() {
    let _card = crate::fsutil::no_way::old_exfat();
    let set = |c: &Card| {
        c.put(Place::Prev, "P");
        c.put(Place::Auto, "B");
    };
    both(set, &["B", "P"], PLAY, 100);
}

#[test]
fn player_cut_after_every_step_with_a_moment_the_core_refuses() {
    both(|c| c.put(Place::Auto, "B"), &["B"], Play { takes: false, ..PLAY }, 80);
}

#[test]
fn player_cut_after_every_step_with_a_retry_left_over() {
    let set = |c: &Card| {
        c.put(Place::Retry, "A");
        c.put(Place::Auto, "B");
    };
    both(set, &["A", "B"], PLAY, 100);
}

#[test]
fn player_cut_after_every_step_with_a_core_that_never_got_ready() {
    let set = |c: &Card| {
        c.put(Place::Prev, "P");
        c.put(Place::Auto, "B");
    };
    both(set, &["B", "P"], Play { boot: At::TimedOut(true), ..PLAY }, 60);
    both(set, &["B", "P"], Play { boot: At::TimedOut(false), ..PLAY }, 20);
}

/// An older version's raw Auto beside a newer packed one, and that one's second name.
#[test]
fn player_cut_after_every_step_after_other_versions() {
    let set = |c: &Card| {
        c.put_bytes(&c.family().name(false, Place::Auto), &raw("R"));
        c.put(Place::Auto, "B");
        fs::hard_link(c.auto(), c.path(Place::PrevNew)).unwrap();
        assert_eq!(fs::metadata(c.auto()).unwrap().nlink(), 2);
    };
    both(set, &["R", "B"], PLAY, 100);
}

#[test]
fn player_cut_after_every_step_after_from_the_start_and_without_continue() {
    let set = |c: &Card| {
        c.put(Place::Prev, "P");
        c.put(Place::Auto, "B");
    };
    both(set, &["B", "P"], Play { start: Start::Over, ..PLAY }, 60);
    both(set, &["B", "P"], Play { start: Start::Without, ..PLAY }, 60);
}

/// A card that can't rename without replacing: whatever happens, everything stays where it is. The sessions after it are on
/// one that can.
#[test]
fn player_cut_after_every_step_on_a_card_that_cannot_move_safely() {
    let set = |c: &Card| {
        c.put(Place::Taken, "A");
        c.put(Place::Prev, "P");
        c.put(Place::Auto, "B");
    };
    for fixed in [Some(Fixed::Always), Some(Fixed::Today)] {
        both(set, &["A", "B", "P"], Play { fixed, ..PLAY }, 25);
        both(set, &["A", "B", "P"], Play { fixed, takes: false, ..PLAY }, 25);
        both(set, &["A", "B", "P"], Play { fixed, boot: At::TimedOut(true), ..PLAY }, 5);
        // For good, that is not a single step.
        both(set, &["A", "B", "P"], Play { fixed, start: Start::Without, ..PLAY }, if fixed == Some(Fixed::Always) { 0 } else { 5 });
    }
    for rotates in PLAYERS {
        // Refused by the core, and never ready: apart from the mark not a single file more, less or other than before.
        for p in [Play { takes: false, ..PLAY }, Play { boot: At::TimedOut(true), ..PLAY }, Play { start: Start::Without, ..PLAY }] {
            let card = Card::new();
            set(&card);
            card.put_bytes(&card.private(Kind::New), &packed("W"));
            card.put_bytes(&card.family().free_kept(true).unwrap(), &packed("K"));
            let but_the_mark = |c: &Card| c.files().into_iter().filter(|(_, b)| b != MARK).collect::<Vec<_>>();
            let before = but_the_mark(&card);
            play(&card, &Play { rotates, fixed: Some(Fixed::Always), ..p }, &RefCell::default(), true);
            assert_eq!(but_the_mark(&card), before, "{p:?}");
        }
        for why in [Fixed::Always, Fixed::Today] {
            let card = Card::new();
            set(&card);
            let seen = RefCell::default();
            play(&card, &Play { rotates, fixed: Some(why), ..PLAY }, &seen, true);
            let seen = seen.into_inner();
            assert_eq!((seen.given, seen.done.len()), (vec![raw("B")], 0));
            assert!(card.holds(&card.auto(), "B") && card.holds(&card.path(Place::Prev), "P"));
            // The newest lies whole beside it when a later start can put it away; nothing piles up where none can.
            assert_eq!((card.has("N1"), card.has("N2")), (false, why == Fixed::Today), "{why:?}");
            let mut s = card.open(rotates);
            let boot = Steered::new(s.epochs(), At::Ready);
            assert_eq!(go_on(&mut s, &boot).len(), 300);
        }
    }
}

/// While the core boots and after it gave up nothing is touched, nothing is written and nothing is asked of the core.
#[test]
fn a_core_that_is_not_ready_changes_nothing() {
    for (at, saved) in [(At::Waiting, MomentSaved::Untouched), (At::Dead, MomentSaved::Failed)] {
        for rotates in PLAYERS {
            let card = Card::new();
            card.put(Place::Taken, "A");
            card.put(Place::Prev, "P");
            card.put(Place::Auto, "B");
            let before = card.files();
            let mut s = card.open(rotates);
            let boot = Steered::new(s.epochs(), at);
            assert!(matches!(s.claim(&boot), Claim::NotNow));
            assert_eq!(s.attempt(&boot).unwrap_err().0, saved);
            assert_eq!(s.rescue().promote(&boot), None);
            drop(s);
            assert_eq!(card.files(), before, "{at:?}");
        }
    }
}

// ---- The mark -------------------------------------------------------------------------------------------------------

/// Every single step of the mark fails once: no core gets the moment unless the mark is on the card all the same. Then the
/// player starts without it, plays and saves: the moment is still there.
#[test]
fn no_mark_no_load() {
    for rotates in PLAYERS {
        let set = || {
            let card = Card::new();
            card.put(Place::Prev, "P");
            card.put(Place::Auto, "B");
            card
        };
        let card = set();
        let ((), log) = record(|_, _| None, || card.family().mark().map(|_| ()).unwrap());
        assert!(log.iter().any(|e| e.step == "make") && log.iter().any(|e| e.step == "sync_dir"));
        let mut refused = 0;
        for at in 0..log.len() {
            for errno in [libc::ENOSPC, libc::EIO, libc::EROFS, libc::EMFILE] {
                if !CALLS.contains(&log[at].step) {
                    continue;
                }
                let what = format!("{rotates:?} errno {errno} at {} of {}", log[at].step, log[at].path.display());
                let card = set();
                let mut s = card.open(rotates);
                let boot = Steered::new(s.epochs(), At::Ready);
                // The start looks at the names before it marks: the same step, counted from the first look at the mark.
                let (held, mut n) = (card.family().held(), None);
                let hook = move |_: &'static str, path: &Path| {
                    if n.is_none() && path == held {
                        n = Some(0);
                    }
                    let i = n.as_mut()?;
                    *i += 1;
                    (*i == at + 1).then_some(errno)
                };
                let (claim, _) = record(hook, || s.claim(&boot));
                match claim {
                    Claim::Unprotected(_) => {
                        refused += 1;
                        assert!(card.holds(&card.auto(), "B") && card.holds(&card.path(Place::Prev), "P"), "{what}: moved without its mark");
                        assert_eq!(s.put_aside(), Some(Aside::Stuck));
                    }
                    Claim::Ready(_) => assert_eq!(fs::read(card.family().held()).ok().as_deref(), Some(MARK), "{what}: a core got it without its mark"),
                    other => panic!("{what}: {other:?}"),
                }
                drop(s);
                // The next start: "Start without it", play, save.
                let seen = RefCell::default();
                play(&card, &Play { rotates, start: Start::Without, ..PLAY }, &seen, true);
                assert_eq!(seen.borrow().done, ["N1", "N2"], "{what}");
                assert!(seen.borrow().given.is_empty() && card.has("B") && card.has("P"), "{what}");
            }
        }
        assert!(refused >= 20, "{refused}");
    }
}

/// A full card: the mark that waits under a private name needs no room for data. When the folder has no room for its new
/// name either, no core gets the moment, and all three lie where they lay.
#[test]
fn a_parked_mark_works_on_a_full_card() {
    let set = || {
        let card = Card::new();
        play(&card, &PLAY, &RefCell::default(), true);
        assert!(card.family().parked().unwrap().is_some(), "a session leaves one behind");
        assert!(!card.family().held().exists());
        card
    };
    for rotates in PLAYERS {
        let card = set();
        let mut s = card.open(rotates);
        let boot = Steered::new(s.epochs(), At::Ready);
        let full = |step: &'static str, _: &Path| ["make", "write", "make_dir"].contains(&step).then_some(libc::ENOSPC);
        let (claim, _) = record(full, || s.claim(&boot));
        assert!(matches!(claim, Claim::Ready(m) if m.bytes == raw("N2")));

        let card = set();
        let before = card.files();
        let mut s = card.open(rotates);
        let boot = Steered::new(s.epochs(), At::Ready);
        let full = |step: &'static str, _: &Path| ["make", "write", "make_dir", "rename"].contains(&step).then_some(libc::ENOSPC);
        let (claim, _) = record(full, || s.claim(&boot));
        assert!(matches!(claim, Claim::Unprotected(b) if b.trouble() == Trouble::Full));
        assert_eq!(card.files(), before);
    }
}

/// A mark that can be seen may still be missing on the card after a power cut.
#[test]
fn an_old_mark_counts_only_when_synced() {
    let card = Card::new();
    card.put(Place::Auto, "B");
    fs::write(card.family().held(), MARK).unwrap();
    // Until something is moved: whoever goes by what can be seen gets that far.
    let fails = || {
        let mut moved = false;
        move |step: &'static str, _: &Path| {
            moved |= step == "rename";
            (!moved && ["sync_dir", "sync_fs"].contains(&step)).then_some(libc::EIO)
        }
    };
    for _ in 0..2 {
        let mut s = card.open(Rotates::Yes);
        let boot = Steered::new(s.epochs(), At::Ready);
        let (claim, _) = record(fails(), || s.claim(&boot));
        assert!(matches!(claim, Claim::Unprotected(_)), "{claim:?}");
        assert!(card.family().held().exists() && card.holds(&card.auto(), "B"));
        assert!(record(fails(), || card.family().ready_to_continue()).0.is_err(), "the shelf asks as well");
    }
    assert_eq!(card.family().ready_to_continue(), Ok(()));
    let mut s = card.open(Rotates::Yes);
    let boot = Steered::new(s.epochs(), At::Ready);
    assert_eq!(go_on(&mut s, &boot), raw("B"));
}

/// Something else under the mark's name protects nothing, and it isn't ours to clear away.
#[test]
fn a_foreign_file_is_no_mark() {
    for rotates in PLAYERS {
        for what in ["file", "empty", "folder", "link"] {
            let card = Card::new();
            card.put(Place::Auto, "B");
            let held = card.family().held();
            match what {
                "file" => fs::write(&held, THEIRS).unwrap(),
                "empty" => fs::write(&held, b"").unwrap(),
                "folder" => fs::create_dir(&held).unwrap(),
                _ => {
                    fs::write(card.dir.join("states/elsewhere"), MARK).unwrap();
                    std::os::unix::fs::symlink("elsewhere", &held).unwrap();
                }
            }
            let there = fs::symlink_metadata(&held).unwrap().ino();
            assert_eq!(card.family().ready_to_continue(), Err(Blocked::InTheWay(held.clone())), "{what}");
            let seen = RefCell::default();
            play(&card, &Play { rotates, ..PLAY }, &seen, false);
            assert_eq!((seen.borrow().given.len(), seen.borrow().done.len()), (0, 0), "{what}");
            assert!(card.holds(&card.auto(), "B") && fs::symlink_metadata(&held).unwrap().ino() == there, "{what}");
            // What was played waits. With the thing out of the way everything goes on.
            assert!(card.has("N2"), "{what}");
            if what == "folder" { fs::remove_dir(&held).unwrap() } else { fs::remove_file(&held).unwrap() }
            assert_eq!(card.family().ready_to_continue(), Ok(()), "{what}");
            let mut s = card.open(rotates);
            let boot = Steered::new(s.epochs(), At::Ready);
            assert_eq!(go_on(&mut s, &boot), raw("B"), "{what}");
            assert!(card.holds(&slots::state_path(&card.base(), 0), "N2") || card.holds(&slots::state_path(&card.base(), 1), "N2"), "{what}");
        }
    }
}

/// Changes one byte in the middle: same file, same length, same time.
fn change(path: &Path) -> Vec<u8> {
    let (mut b, time) = (fs::read(path).unwrap(), fs::metadata(path).unwrap().modified().unwrap());
    let n = b.len() / 2;
    b[n] ^= 0xff;
    let f = File::options().write(true).open(path).unwrap();
    f.write_all_at(&b, 0).unwrap();
    f.set_modified(time).unwrap();
    b
}

/// Another program writes into the mark while the card is asked to keep it, after it was looked at: the card has something
/// else then. No core gets the moment, at a start or from the menu, on a card that moves files and on one that doesn't,
/// whether the mark lay there or was just made.
#[test]
fn a_mark_changed_while_it_is_synced_is_none() {
    for rotates in PLAYERS {
        for there in [true, false] {
            for (fixed, menu) in [(false, false), (true, false), (false, true)] {
                let what = format!("{rotates:?}, there {there}, fixed {fixed}, menu {menu}");
                let card = Card::new();
                card.put(Place::Prev, "P");
                card.put(Place::Auto, "B");
                let held = card.family().held();
                if there {
                    fs::write(&held, MARK).unwrap();
                }
                let _fixed = fixed.then(|| on_fixed(Why::Trouble("test".into())));
                let mut s = card.open(rotates);
                let boot = Steered::new(s.epochs(), At::Ready);
                let h = held.clone();
                let mut done = false;
                let hook = move |step: &'static str, path: &Path| {
                    if step == "sync_file" && path == h && !done {
                        done = true;
                        change(path);
                    }
                    None
                };
                if menu {
                    s.leave();
                    assert!(record(hook, || s.before_load(&card.auto())).0.is_err(), "{what}: loaded under a mark that isn't one");
                } else {
                    let (claim, _) = record(hook, || s.claim(&boot));
                    assert!(matches!(claim, Claim::Unprotected(Blocked::InTheWay(ref p)) if *p == held), "{what}: loaded under a mark that isn't one");
                    assert_eq!(s.blocked(), Some(Blocked::InTheWay(held.clone())), "{what}");
                }
                assert!(card.holds(&card.auto(), "B") && card.holds(&card.path(Place::Prev), "P"), "{what}: moved");
                assert_eq!(fs::read(&held).unwrap().len(), MARK.len(), "{what}");
            }
        }
    }
}

/// The start's own clearing up runs beside the game. When its turn comes only after the player chose the Continue from the
/// menu, the mark stays until the core has answered.
#[test]
fn the_mark_stays_until_the_core_has_answered() {
    for (taken, read) in [(true, true), (false, true), (false, false)] {
        let card = Card::new();
        card.put(Place::Auto, "B");
        let mut s = card.open(Rotates::Yes);
        let boot = Steered::new(s.epochs(), At::Ready);
        // It lies where it lay: the card couldn't move it at that moment.
        let fixed = on_fixed(Why::Trouble("test".into()));
        assert!(matches!(s.claim(&boot), Claim::InPlace(_)));
        drop(fixed);
        let (go, wait) = mpsc::channel::<()>();
        let inner = s.inner.clone();
        {
            let mut i = s.inner();
            let (moment, again) = i.trying.take().unwrap();
            (i.origin, i.again) = (Some(moment), again);
        }
        s.behind = Some(std::thread::spawn(move || {
            wait.recv().unwrap();
            inner.lock().unwrap().tidy();
        }));
        let handover = s.before_load(&card.auto()).unwrap_or_else(|b| panic!("{b}"));
        go.send(()).unwrap();
        s.settled_behind();
        assert_eq!(fs::read(card.family().held()).ok().as_deref(), Some(MARK), "the mark is gone before the core has the moment");
        if read { handover.done(taken) } else { drop(handover) }
        assert_eq!(card.family().held().exists(), read && !taken, "taken {taken}, read {read}");
        assert!(card.holds(&card.auto(), "B"));
    }
}

/// What an earlier session left waits as well while the Continue can't be marked: nothing in the folder moves, whatever it
/// has to do with it.
#[test]
fn nothing_moves_before_the_continue_has_its_mark() {
    for rotates in PLAYERS {
        let card = Card::new();
        card.put(Place::Auto, "B");
        card.put_bytes(&card.private(Kind::New), &packed("N"));
        card.put_bytes(&with(&card.auto(), ".kept0"), &packed("K"));
        fs::write(card.family().held(), THEIRS).unwrap();
        let before = card.files();
        let mut s = card.open(rotates);
        assert_eq!(card.files(), before, "{rotates:?}: something moved before the Continue had its mark");
        s.without();
        drop(s);
        assert_eq!(card.files(), before);
        // With the name free they go where the player finds them.
        fs::remove_file(card.family().held()).unwrap();
        drop(card.open(rotates));
        assert!(card.holds(&card.auto(), "B") && card.has("N") && card.has("K"));
        assert!((0..2).all(|n| slots::state_path(&card.base(), n).is_file()), "{rotates:?}");

        // Another program brings an Auto while a save makes room for its own.
        let looks = |mut hook: Box<dyn FnMut(&Card, usize, &'static str, &Path)>| {
            let card = Rc::new(Card::new());
            card.put(Place::Auto, "B");
            let mut s = card.open(rotates);
            let boot = Steered::new(s.epochs(), At::Ready);
            go_on(&mut s, &boot);
            let attempt = s.attempt(&boot).unwrap();
            let (there, auto, mut looked) = (card.clone(), card.auto(), 0);
            let (done, _) = record(
                move |step, path| {
                    looked += usize::from(step == "look" && path == auto);
                    hook(&there, looked, step, path);
                    None
                },
                || s.save(attempt, &boot, new("N1")),
            );
            assert!(card.has("N1"), "{done:?}");
            card
        };
        let count = Rc::new(std::cell::Cell::new(0));
        let c = count.clone();
        drop(looks(Box::new(move |_, n, _, _| c.set(n))));
        let most = count.get();
        assert!(most >= 3, "{most}");
        for at in 1..=most {
            let unmarked = Rc::new(std::cell::Cell::new(false));
            let (u, mut put) = (unmarked.clone(), false);
            let card = looks(Box::new(move |card, n, step, path| {
                if n == at && !put && step == "look" {
                    put = true;
                    card.put(Place::Auto, "Q");
                }
                if step == "rename" && path.to_string_lossy().contains(".kept") && card.holds(&card.auto(), "Q") {
                    u.set(u.get() | (fs::read(card.family().held()).ok().as_deref() != Some(MARK)));
                }
            }));
            assert!(!unmarked.get(), "{rotates:?}: another program's Auto was moved without a mark, look {at}");
            assert!(card.has("Q"), "{rotates:?} {at}");
        }
    }
}

// ---- Previous quit and successors ------------------------------------------------------------------------------------

/// Another program writes into Previous quit's file while the game runs, or before it was read: the new content is kept,
/// also with the same length and time, and is never cleared away for the newer one.
#[test]
fn a_changed_previous_quit_stops_everything() {
    for late in [false, true] {
        let card = Card::new();
        card.put(Place::Prev, "P");
        card.put(Place::Auto, "B");
        let prev = card.path(Place::Prev);
        let write_q = || {
            let time = fs::metadata(&prev).unwrap().modified().unwrap();
            // A whole moment of the same length: nothing but its content says that it isn't the one from the start.
            let q = packed("Q");
            assert_eq!(q.len(), fs::read(&prev).unwrap().len());
            let f = File::options().write(true).open(&prev).unwrap();
            f.write_all_at(&q, 0).unwrap();
            f.set_modified(time).unwrap();
            q
        };
        let (mut s, q) = if late {
            // The core runs before the reader is through: what lies there then may be anybody's.
            let (_never, rx) = mpsc::channel();
            let slow = Opening { family: card.family(), data: card.dir.join("data"), prev: Some(rx) };
            let s = slow.begin(Duration::ZERO);
            assert!(matches!(s.inner().prev, PrevBase::Unread(_)));
            (s, packed("P"))
        } else {
            let s = card.open(Rotates::Yes);
            (s, write_q())
        };
        let boot = Steered::new(s.epochs(), At::Ready);
        go_on(&mut s, &boot);
        for name in ["N1", "N2"] {
            assert!(matches!(save(&mut s, &boot, name), Published::Done));
        }
        assert!(s.previous_kept() && card.holds(&prev, "B"));
        assert_eq!(card.kept(), [q], "late reader: {late}");
    }
}

/// The one that takes an older moment's place is changed by another program, before the card confirmed it, or after, up to
/// the last look at it: the older one stays whole, and what the other program wrote does too.
#[test]
fn a_changed_successor_is_never_confirmed() {
    let set = || {
        let card = Card::new();
        card.put(Place::Prev, "P");
        card.put(Place::Auto, "B");
        card
    };
    let write = |path: &Path| {
        let mut b = fs::read(path).unwrap();
        let n = b.len() / 2;
        b[n] ^= 0xff;
        File::options().write(true).open(path).unwrap().write_all_at(&b, 0).unwrap();
        b
    };
    let named = |card: &Card, wanted: &Path| {
        // The card doesn't answer for the folder once the file has its name.
        let wanted = wanted.to_path_buf();
        let mut there = false;
        let _ = card;
        move |step: &'static str, path: &Path| {
            there |= step == "sync_file" && path == wanted;
            (there && ["sync_dir", "sync_fs"].contains(&step)).then_some(libc::EIO)
        }
    };
    for rotates in PLAYERS {
        // Unconfirmed, then changed.
        let card = set();
        let mut s = card.open(rotates);
        let boot = Steered::new(s.epochs(), At::Ready);
        go_on(&mut s, &boot);
        let attempt = s.attempt(&boot).unwrap();
        let (done, _) = record(named(&card, &card.auto()), || s.save(attempt, &boot, new("N1")));
        assert!(matches!(done, Published::Unconfirmed(_)), "{done:?}");
        assert_eq!(done.saved(), MomentSaved::Failed, "not on the card is not saved");
        assert!(card.has("B") && card.has("P") && card.holds(&card.auto(), "N1"));
        let theirs = write(&card.auto());
        assert!(matches!(save(&mut s, &boot, "N2"), Published::Done));
        assert!(card.has_bytes(&theirs) && card.holds(&card.auto(), "N2"), "{rotates:?}");
        assert!(rotates == Rotates::No || card.holds(&card.path(Place::Prev), "B"));
        drop(s);

        // The same without the other program: the next save confirms it, and only then does the older one go.
        let card = set();
        let mut s = card.open(rotates);
        let boot = Steered::new(s.epochs(), At::Ready);
        go_on(&mut s, &boot);
        let attempt = s.attempt(&boot).unwrap();
        record(named(&card, &card.auto()), || s.save(attempt, &boot, new("N1")));
        assert!(matches!(save(&mut s, &boot, "N2"), Published::Done));
        assert_eq!((card.has("B"), card.has("P"), card.has("N1")), (rotates == Rotates::Yes, rotates == Rotates::No, false), "{rotates:?}");
        drop(s);

        // Confirmed, and changed right before the last look at it: nothing older is emptied.
        let card = set();
        let mut s = card.open(rotates);
        let boot = Steered::new(s.epochs(), At::Ready);
        go_on(&mut s, &boot);
        let attempt = s.attempt(&boot).unwrap();
        let theirs = Rc::new(RefCell::new(Vec::new()));
        let t = theirs.clone();
        let hook = move |step: &'static str, path: &Path| {
            if step == "before_last_check" {
                t.borrow_mut().push(write(path));
            }
            None
        };
        let (done, _) = record(hook, || s.save(attempt, &boot, new("N1")));
        assert!(!theirs.borrow().is_empty(), "an older moment was to go");
        for bytes in theirs.borrow().iter() {
            assert!(card.has_bytes(bytes), "{rotates:?}");
        }
        // As Previous quit, B is the one that was written into.
        assert!((rotates == Rotates::Yes || card.has("B")) && card.has("P"), "{rotates:?}: emptied for a file that is another program's");
        assert_eq!(matches!(done, Published::Done), card.holds(&card.auto(), "N1"), "{rotates:?}: {done:?}");
        drop(s);

        // The older one changes while it is compared: it is kept.
        let card = set();
        let mut s = card.open(rotates);
        let boot = Steered::new(s.epochs(), At::Ready);
        go_on(&mut s, &boot);
        let attempt = s.attempt(&boot).unwrap();
        let theirs = Rc::new(RefCell::new(None));
        let t = theirs.clone();
        let hook = move |step: &'static str, path: &Path| {
            if step == "after_first_old_block" && t.borrow().is_none() {
                *t.borrow_mut() = Some(write(path));
            }
            None
        };
        let (done, _) = record(hook, || s.save(attempt, &boot, new("N1")));
        assert!(matches!(done, Published::Done));
        assert_eq!(card.kept(), [theirs.borrow_mut().take().unwrap()], "{rotates:?}");
    }

    // Previous quit's new name isn't confirmed, and then another program writes into it.
    for change in [true, false] {
        let card = set();
        let prev = card.path(Place::Prev);
        let mut s = card.open(Rotates::Yes);
        let boot = Steered::new(s.epochs(), At::Ready);
        go_on(&mut s, &boot);
        let attempt = s.attempt(&boot).unwrap();
        let (done, _) = record(named(&card, &prev), || s.save(attempt, &boot, new("N1")));
        assert!(matches!(done, Published::Done), "{done:?}");
        assert!(!s.previous_kept() && card.has("P") && card.holds(&prev, "B"));
        let theirs = if change { write(&prev) } else { fs::read(&prev).unwrap() };
        assert!(matches!(save(&mut s, &boot, "N2"), Published::Done));
        assert!(card.has_bytes(&theirs));
        assert_eq!(card.has("P"), change, "P goes for the moment that was proven, and for nothing else");
        assert_eq!(s.previous_kept(), !change);
    }
}

/// A save that couldn't get Auto's name waits under a private one. The next save clears it away, and just then another
/// program writes into the new Auto: that is no saved moment. Nothing older moves for it, and what is called saved is on the
/// card byte for byte.
#[test]
fn a_save_that_was_changed_while_the_last_one_goes_is_not_saved() {
    for rotates in PLAYERS {
        for origin in [false, true] {
            for always in [false, true] {
                let what = format!("{rotates:?}, origin {origin}, always {always}");
                let card = Card::new();
                card.put(Place::Prev, "P");
                if origin {
                    card.put(Place::Auto, "B");
                }
                let mut s = card.open(rotates);
                let boot = Steered::new(s.epochs(), At::Ready);
                if origin {
                    go_on(&mut s, &boot);
                }
                let auto = card.auto();
                let attempt = s.attempt(&boot).unwrap();
                let a = auto.clone();
                let (first, _) = record(move |step, path| (step == "rename" && path == a).then_some(libc::EIO), || s.save(attempt, &boot, new("N0")));
                assert!(matches!(first, Published::Held(_)) && card.has("N0"), "{what}: {first:?}");
                let attempt = s.attempt(&boot).unwrap();
                let theirs = Rc::new(RefCell::new(Vec::new()));
                let (t, a) = (theirs.clone(), auto.clone());
                let hook = move |step: &'static str, path: &Path| {
                    if step == "before_last_check" && path == a && (always || t.borrow().is_empty()) {
                        t.borrow_mut().push(change(path));
                    }
                    None
                };
                let (done, _) = record(hook, || s.save(attempt, &boot, new("N1")));
                assert!(!theirs.borrow().is_empty(), "{what}: the one that waited was to go");
                assert_eq!(matches!(done, Published::Done), !always, "{what}: {done:?}");
                assert!(always || card.holds(&auto, "N1"), "{what}: called saved, and it isn't there");
                for bytes in theirs.borrow().iter() {
                    assert!(card.has_bytes(bytes), "{what}");
                }
                if always {
                    assert!(card.holds(&card.path(Place::Prev), "P") && (!origin || card.has("B")), "{what}: an older moment went for one that isn't there");
                    assert!(card.has("N0"), "{what}: the one that waited is the newest that is whole");
                } else if origin && rotates == Rotates::Yes {
                    assert!(card.holds(&card.path(Place::Prev), "B"), "{what}");
                }
            }
        }
    }
}

// ---- What is found --------------------------------------------------------------------------------------------------

/// Files under private names that this process didn't make, and other programs' files under the family's names: after two
/// sessions with two saves each they hold what they held. Those under private names have the same name.
#[test]
fn a_found_file_is_never_written() {
    let whole = packed("Z");
    let mut wrong_sum = whole.clone();
    let n = wrong_sum.len() / 2;
    wrong_sum[n] ^= 0xff;
    for rotates in PLAYERS {
        let card = Card::new();
        card.put(Place::Auto, "B");
        fs::create_dir(card.dir.join("states/.pui-empty")).unwrap();
        let mut private = Vec::new();
        for kind in [Kind::New, Kind::Out, Kind::Mark] {
            for bytes in [&b""[..], &whole[..whole.len() - 7], &wrong_sum, THEIRS] {
                let path = card.private(kind);
                card.put_bytes(&path, bytes);
                private.push((path.clone(), bytes.to_vec()));
            }
        }
        let put_away = card.dir.join("states/.pui-empty").join(card.private(Kind::Out).file_name().unwrap());
        card.put_bytes(&put_away, b"");
        private.push((put_away, Vec::new()));
        for name in ["N1", "N2"] {
            let mut s = card.open(rotates);
            let boot = Steered::new(s.epochs(), At::Ready);
            go_on(&mut s, &boot);
            for again in ["", " again"] {
                assert!(matches!(save(&mut s, &boot, &format!("{name}{again}")), Published::Done));
            }
        }
        for (path, bytes) in private {
            assert_eq!(fs::read(&path).ok().as_ref(), Some(&bytes), "{rotates:?}: a found file changed: {}", path.display());
        }

        // Under the names themselves: a kept name, never emptied.
        for place in [Place::Auto, Place::Taken, Place::Retry, Place::Prev, Place::PrevNew] {
            for bytes in [&b""[..], &whole[..whole.len() - 7], &wrong_sum, THEIRS] {
                let card = Card::new();
                if place != Place::Auto {
                    card.put(Place::Auto, "B");
                }
                card.put_bytes(&card.path(place), bytes);
                for saves in [&["N1", "N2"], &["N3", "N4"]] {
                    let seen = RefCell::default();
                    play(&card, &Play { rotates, saves, ..PLAY }, &seen, true);
                    assert_eq!(seen.borrow().done, *saves, "{rotates:?} {place:?}");
                }
                if place == Place::Prev && rotates == Rotates::No {
                    assert_eq!(fs::read(card.path(place)).unwrap(), bytes, "not this player's");
                } else {
                    assert_eq!(card.kept(), [bytes.to_vec()], "{rotates:?} {place:?}");
                }
            }
        }
    }
}

/// The process ended with its own private file half written, or whole: nothing tells the first from another program's, so
/// it stays. The whole one is progress and gets a slot.
#[test]
fn a_whole_moment_under_a_private_name_is_not_lost() {
    for rotates in PLAYERS {
        let card = Card::new();
        card.put(Place::Auto, "B");
        let (half, whole) = (card.private(Kind::New), card.private(Kind::New));
        card.put_bytes(&half, &packed("H")[..20]);
        card.put_bytes(&whole, &packed("W"));
        let s = card.open(rotates);
        assert_eq!(fs::read(&half).unwrap(), &packed("H")[..20]);
        assert!(!whole.exists());
        assert_eq!(fs::read(slots::state_path(&card.base(), 0)).unwrap(), raw("W"));
        drop(s);
    }
}

/// A raw moment of an old version has no sums that could prove what it is: a core goes on from it, and it is compared and
/// kept, never emptied.
#[test]
fn raw_and_foreign_contents_compare_but_never_empty() {
    for rotates in PLAYERS {
        for place in [Place::Auto, Place::Taken, Place::Prev] {
            let card = Card::new();
            let path = card.family().name(false, place);
            card.put_bytes(&path, &raw("R"));
            if place == Place::Prev {
                card.put(Place::Auto, "B");
            }
            let mut s = card.open(rotates);
            let boot = Steered::new(s.epochs(), At::Ready);
            assert_eq!(go_on(&mut s, &boot), raw(if place == Place::Prev { "B" } else { "R" }));
            for name in ["N1", "N2"] {
                assert!(matches!(save(&mut s, &boot, name), Published::Done));
            }
            drop(s);
            let mut s = card.open(rotates);
            let boot = Steered::new(s.epochs(), At::Ready);
            assert_eq!(go_on(&mut s, &boot), raw("N2"));
            assert!(matches!(save(&mut s, &boot, "N3"), Published::Done));
            assert!(card.has_bytes(&raw("R")), "{rotates:?} {place:?}");
        }
    }
}

// ---- Who may write ---------------------------------------------------------------------------------------------------

/// A slot this session wrote.
fn capture(s: &Session, card: &Card, slot: usize, name: &str) -> PathBuf {
    let path = slots::state_path(&card.base(), slot);
    crate::state_file::lay_out(&path, &raw(name)).unwrap();
    s.captures().note(&path, &raw(name));
    path
}

#[test]
fn a_hung_capture_leaves_the_right_to_the_watchdog() {
    for rotates in PLAYERS {
        let card = Card::new();
        card.put(Place::Auto, "B");
        let mut s = card.open(rotates);
        let boot = Steered::new(s.epochs(), At::Ready);
        go_on(&mut s, &boot);
        // The newest is the one captured last, whatever the files' times say.
        let first = capture(&s, &card, 0, "S1");
        File::options().write(true).open(&first).unwrap().set_modified(SystemTime::now() + Duration::from_secs(86_400)).unwrap();
        let slot = capture(&s, &card, 1, "S2");
        let taken = SystemTime::UNIX_EPOCH + Duration::from_secs(1_700_000_000);
        File::options().write(true).open(&slot).unwrap().set_modified(taken).unwrap();
        assert_eq!(s.rescue().promote(&boot), None, "nobody is saving");
        // The core is asked for its state and hangs.
        let attempt = s.attempt(&boot).unwrap();
        assert_eq!(s.rescue().promote(&boot), Some(slot));
        assert!(card.holds(&card.auto(), "S2"));
        assert_eq!(fs::metadata(card.auto()).unwrap().modified().unwrap(), taken, "as old as it is");
        assert!(rotates == Rotates::No || card.holds(&card.path(Place::Prev), "B"));
        // It answers after all: too late, and what it says is not lost.
        assert!(matches!(s.save(attempt, &boot, new("N1")), Published::Held(_)));
        assert!(card.holds(&card.auto(), "S2") && card.has("N1"));
        assert_eq!(s.rescue().promote(&boot), None, "one for each attempt");
        drop(s);
        drop(card.open(rotates));
        assert!(card.holds(&slots::state_path(&card.base(), 2), "N1"), "the next start gives it a slot");
    }
}

/// The writer at every one of its steps, and the watchdog wakes up right then: one of the two writes.
#[test]
fn one_attempt_one_writer() {
    let steps = {
        let card = Card::new();
        card.put(Place::Auto, "B");
        let mut s = card.open(Rotates::Yes);
        let boot = Steered::new(s.epochs(), At::Ready);
        go_on(&mut s, &boot);
        let attempt = s.attempt(&boot).unwrap();
        record(|_, _| None, || s.save(attempt, &boot, new("N1"))).1.len()
    };
    assert!(steps > 40, "{steps}");
    for at in 0..steps {
        let card = Card::new();
        card.put(Place::Auto, "B");
        let mut s = card.open(Rotates::Yes);
        let boot = Steered::new(s.epochs(), At::Ready);
        go_on(&mut s, &boot);
        capture(&s, &card, 0, "S1");
        let attempt = s.attempt(&boot).unwrap();
        let watchdog = Rc::new(RefCell::new(None));
        let (w, rescue, mut n) = (watchdog.clone(), s.rescue(), 0);
        let hook = move |_: &'static str, _: &Path| {
            n += 1;
            if n == at + 1 {
                let rescue = rescue.clone();
                *w.borrow_mut() = Some(std::thread::spawn(move || rescue.promote(&crate::resume_gate::Loaded::new(rescue.epochs()))));
            }
            None
        };
        let (done, _) = record(hook, || s.save(attempt, &boot, new("N1")));
        let promoted = watchdog.borrow_mut().take().unwrap().join().unwrap();
        assert!(matches!(done, Published::Done) && promoted.is_none(), "step {at}: {done:?}, {promoted:?}");
        assert!(card.holds(&card.auto(), "N1") && card.holds(&card.path(Place::Prev), "B"), "step {at}");
    }
}

#[test]
fn the_watchdog_takes_only_its_own() {
    let start = |card: &Card, takes: bool| {
        let mut s = card.open(Rotates::Yes);
        let boot = Steered::new(s.epochs(), At::Ready);
        match s.claim(&boot) {
            Claim::Ready(_) if takes => s.accepted(),
            Claim::Ready(_) => {
                assert_eq!(s.refuse(), Aside::Slot(0));
            }
            Claim::Nothing => {}
            other => panic!("{other:?}"),
        }
        (s, boot)
    };
    // The refused moment is the newest slot there is, by its file and by its number.
    let card = Card::new();
    card.put(Place::Auto, "B");
    let (mut s, boot) = start(&card, false);
    let _attempt = s.attempt(&boot).unwrap();
    assert_eq!(s.rescue().promote(&boot), None, "a refused moment is no Continue");
    assert!(!card.auto().exists());
    drop(s);
    // A kept one that got a slot at this start, with a time in the future.
    let card = Card::new();
    let kept = card.family().free_kept(true).unwrap();
    card.put_bytes(&kept, &packed("K"));
    File::options().write(true).open(&kept).unwrap().set_modified(SystemTime::now() + Duration::from_secs(86_400)).unwrap();
    let (mut s, boot) = start(&card, true);
    assert!(card.holds(&slots::state_path(&card.base(), 0), "K"));
    let attempt = s.attempt(&boot).unwrap();
    assert_eq!(s.rescue().promote(&boot), None);
    // One of its own after all, older by its file.
    let slot = capture(&s, &card, 1, "S1");
    File::options().write(true).open(&slot).unwrap().set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(1_000)).unwrap();
    assert_eq!(s.rescue().promote(&boot), Some(slot));
    assert!(card.holds(&card.auto(), "S1"));
    drop((attempt, s));
    // Another program puts a file in place of the slot, and writes into the slot's own file: same length.
    let card = Card::new();
    let (mut s, boot) = start(&card, true);
    let one = capture(&s, &card, 0, "S1");
    let two = capture(&s, &card, 1, "S2");
    fs::write(card.dir.join("states/theirs"), raw("F")).unwrap();
    fs::rename(card.dir.join("states/theirs"), &one).unwrap();
    File::options().write(true).open(&two).unwrap().write_all_at(b"X", 1).unwrap();
    let _attempt = s.attempt(&boot).unwrap();
    assert_eq!(s.rescue().promote(&boot), Some(one));
    assert!(card.holds(&card.auto(), "S1"), "what was captured, not what has its name");
    drop(s);
    // After a restart of the core, and after a newer Continue, the captures from before are none.
    let card = Card::new();
    let (mut s, boot) = start(&card, true);
    capture(&s, &card, 0, "S1");
    s.captures().forget();
    let _attempt = s.attempt(&boot).unwrap();
    assert_eq!(s.rescue().promote(&boot), None);
    capture(&s, &card, 0, "S2");
    assert!(matches!(save(&mut s, &boot, "N1"), Published::Done));
    let _attempt = s.attempt(&boot).unwrap();
    assert_eq!(s.rescue().promote(&boot), None, "Continue is newer");
    assert!(card.holds(&card.auto(), "N1"));
}

/// The boot goes another way, or another core starts, between the question and the last step: no new Continue, and what was
/// handed over is kept.
#[test]
fn a_permission_from_before_is_void() {
    for rotates in PLAYERS {
        for to in [At::Dead, At::Waiting, At::TimedOut(false)] {
            let card = Card::new();
            card.put(Place::Auto, "B");
            let mut s = card.open(rotates);
            let boot = Steered::new(s.epochs(), At::Ready);
            go_on(&mut s, &boot);
            let attempt = s.attempt(&boot).unwrap();
            boot.go(to);
            assert!(matches!(s.save(attempt, &boot, new("N1")), Published::Held(_)), "{to:?}");
            assert!(!card.auto().exists() && card.has("B") && card.has("N1"), "{to:?}");
        }
        // Right before the new one gets its name.
        let card = Card::new();
        card.put(Place::Auto, "B");
        let mut s = card.open(rotates);
        let boot = Steered::new(s.epochs(), At::Ready);
        go_on(&mut s, &boot);
        assert!(matches!(save(&mut s, &boot, "N1"), Published::Done));
        let attempt = s.attempt(&boot).unwrap();
        let (epochs, taken) = (s.epochs().clone(), card.path(Place::Taken));
        let hook = move |step: &'static str, path: &Path| {
            if step == "rename" && path == taken {
                epochs.raise();
            }
            None
        };
        let (done, _) = record(hook, || s.save(attempt, &boot, new("N2")));
        assert!(matches!(done, Published::Held(_)));
        assert!(card.holds(&card.auto(), "N1") && card.has("N2"), "the one before has its name again");

        // While another program's file, which was quicker, is put aside: the second try asks again.
        let card = Card::new();
        let mut s = card.open(rotates);
        let boot = Steered::new(s.epochs(), At::Ready);
        let attempt = s.attempt(&boot).unwrap();
        let (epochs, auto, mut put) = (s.epochs().clone(), card.auto(), false);
        let hook = move |step: &'static str, path: &Path| {
            if step == "rename" && path == auto && !put {
                put = true;
                fs::write(path, THEIRS).unwrap();
            }
            if put && step == "sync_dir" {
                epochs.raise();
            }
            None
        };
        let (done, _) = record(hook, || s.save(attempt, &boot, new("N1")));
        assert!(matches!(done, Published::Held(_)) && !card.holds(&card.auto(), "N1"), "{rotates:?}: written with a permit that was void: {done:?}");
        assert!(card.has("N1") && card.has_bytes(THEIRS));
    }
}

/// Two sessions count the same way. Neither takes the other's numbers, and a permission that ends right after it was asked
/// about is no permit for what comes next.
#[test]
fn a_permit_belongs_to_one_session_and_one_moment_of_it() {
    let ready = |e: &Epochs| match Steered::new(e, At::Ready).state() {
        BootState::Ready(c) => c,
        other => panic!("{other:?}"),
    };
    let (mine, other) = (Epochs::default(), Epochs::default());
    let (desk, elsewhere) = (Desk::new(&mine), Desk::new(&other));
    let (attempt, foreign) = (desk.begin().unwrap(), elsewhere.begin().unwrap());
    assert_eq!(desk.take(&ready(&other), &attempt).expect_err("another session's core"), desk::Refused::Stale);
    assert_eq!(desk.take(&ready(&mine), &foreign).expect_err("another session's attempt"), desk::Refused::Taken);
    let e = mine.clone();
    desk::BETWEEN.with(|b| *b.borrow_mut() = Some(Box::new(move || { e.raise(); })));
    let permit = desk.take(&ready(&mine), &attempt).unwrap();
    assert!(!permit.holds(), "the core was started again after the question");
}

/// The boot ran out of time and its moment can't be put away: the core isn't asked for anything until it is.
#[test]
fn a_core_that_never_got_ready_is_not_asked_beside_its_moment() {
    for rotates in PLAYERS {
        let card = Card::new();
        card.put(Place::Auto, "B");
        fs::create_dir(card.family().held()).unwrap();
        let mut s = card.open(rotates);
        let boot = Steered::new(s.epochs(), At::TimedOut(true));
        assert!(matches!(s.claim(&boot), Claim::PutAside(Aside::Stuck)));
        for _ in 0..2 {
            let refused = s.attempt(&boot).expect_err("the core would be asked for its state");
            assert_eq!((refused.0, refused.1.is_some()), (MomentSaved::Failed, true));
        }
        assert!(card.holds(&card.auto(), "B"));
        fs::remove_dir(card.family().held()).unwrap();
        assert!(matches!(save(&mut s, &boot, "N1"), Published::Done));
        assert!(card.holds(&card.auto(), "N1") && card.has("B"), "{rotates:?}");
    }
}

/// An earlier permit is still out: there is no second attempt beside it.
#[test]
fn a_new_attempt_waits_for_the_last_permit() {
    let epochs = Epochs::default();
    let desk = Desk::new(&epochs);
    let boot = Steered::new(&epochs, At::Ready);
    let cleared = || match boot.state() {
        BootState::Ready(c) => c,
        other => panic!("{other:?}"),
    };
    let first = desk.begin().unwrap();
    let permit = desk.take(&cleared(), &first).unwrap();
    assert!(desk.begin().is_none() && desk.running().is_none());
    assert_eq!(desk.take(&cleared(), &first).unwrap_err(), desk::Refused::Taken);
    desk.hold(true);
    assert!(!permit.holds(), "a moment waits to be put away");
    drop(permit);
    let second = desk.begin().unwrap();
    assert_eq!(desk.take(&cleared(), &second).unwrap_err(), desk::Refused::Held);
    desk.hold(false);
    let old = cleared();
    epochs.raise();
    assert_eq!(desk.take(&old, &second).unwrap_err(), desk::Refused::Stale);
    assert_eq!(desk.take(&cleared(), &first).unwrap_err(), desk::Refused::Taken, "not the attempt that runs");
    assert!(desk.take(&cleared(), &second).unwrap().holds());
}

// ---- The rest of a session --------------------------------------------------------------------------------------------

/// A moment that couldn't be put away: what is played is saved beside it, one file however often the game is saved, and
/// the next start finds both.
#[test]
fn a_moment_in_the_way_costs_no_progress() {
    for rotates in PLAYERS {
        let card = Card::new();
        card.put(Place::Auto, "B");
        fs::create_dir(card.family().held()).unwrap();
        let mut s = card.open(rotates);
        let boot = Steered::new(s.epochs(), At::Ready);
        assert!(matches!(s.claim(&boot), Claim::Unprotected(_)));
        s.without();
        for name in ["N1", "N2", "N3"] {
            let done = save(&mut s, &boot, name);
            assert!(matches!(&done, Published::Held(Blocked::InTheWay(p)) if *p == card.family().held()), "{done:?}");
        }
        assert_eq!((card.has("N1"), card.has("N2"), card.has("N3")), (false, false, true), "only the newest");
        // Out of the way, still in the same session.
        fs::remove_dir(card.family().held()).unwrap();
        assert!(matches!(save(&mut s, &boot, "N4"), Published::Done));
        assert!(card.holds(&card.auto(), "N4") && card.has("B") && !card.has("N3"), "{rotates:?}");
    }
}

/// Two moments wait to be put away and the first one's turn fails: the second goes all the same, and the first isn't
/// forgotten. Nor is another program's file that was carried off and couldn't be opened just then.
#[test]
fn one_that_cannot_be_put_away_takes_no_other_with_it() {
    let card = Card::new();
    let s = card.open(Rotates::Yes);
    let mut i = s.inner();
    for name in ["X", "Y"] {
        let path = card.private(Kind::Out);
        card.put_bytes(&path, &packed(name));
        i.held.push(own(&path).unwrap());
    }
    let mut failed = false;
    let hook = move |step: &'static str, _: &Path| (step == "rename" && !std::mem::replace(&mut failed, true)).then_some(libc::EIO);
    assert!(record(hook, || i.settle()).0.is_err());
    assert_eq!((i.held.len(), card.kept()), (1, vec![packed("Y")]), "the second one waits for nothing");
    assert_eq!(i.settle(), Ok(()));
    assert_eq!((i.held.len(), card.kept().len()), (0, 2));

    let lost = card.dir.join("states/.pui-empty").join(card.private(Kind::Out).file_name().unwrap());
    fs::create_dir_all(lost.parent().unwrap()).unwrap();
    fs::write(&lost, THEIRS).unwrap();
    let stray = Stray { path: lost.clone(), file: None, why: io::Error::from_raw_os_error(libc::EMFILE) };
    record(|step, _| (step == "open").then_some(libc::EMFILE), || i.see_to(Some(stray)));
    assert!(lost.exists() && i.held.is_empty(), "it keeps nothing else from happening");
    assert_eq!(i.settle(), Ok(()));
    assert!(!lost.exists() && card.kept().contains(&THEIRS.to_vec()), "it lies where nobody looks");
}

/// A kept moment moves into a free slot, the slot's file changes just before the packed one goes, and the way back carries
/// another program's file along. All of it stays where the player finds it.
#[test]
fn a_file_carried_off_while_a_slot_is_filled_is_kept() {
    let card = Card::new();
    let kept = with(&card.auto(), ".kept0");
    card.put_bytes(&kept, &packed("K"));
    let (states, slot) = (card.dir.join("states"), slots::state_path(&card.base(), 0));
    let elsewhere = card.dir.join("elsewhere");
    let changed = Rc::new(RefCell::new(None));
    let (c, e, s) = (changed.clone(), elsewhere.clone(), slot.clone());
    let hook = move |step: &'static str, path: &Path| {
        if step == "before_last_check" && path == s && c.borrow().is_none() {
            *c.borrow_mut() = Some(change(path));
        }
        // On the way back, after the last look at the name.
        if step == "rename" && path == kept && c.borrow().is_some() && !e.exists() {
            let out = fs::read_dir(&states).unwrap().map(|e| e.unwrap().path()).find(|p| kind_of(p) == Some(Kind::Out)).unwrap();
            fs::rename(&out, &e).unwrap();
            fs::write(&out, THEIRS).unwrap();
            return None;
        }
        // Their file can't go back to where they put it.
        (step == "rename" && kind_of(path) == Some(Kind::Out) && e.exists()).then_some(libc::EIO)
    };
    drop(record(hook, || card.open(Rotates::Yes)));
    let changed = changed.take().expect("the packed one was to go");
    assert_eq!(fs::read(&slot).unwrap(), changed, "another program's change in the slot");
    assert!(is(&fs::read(&elsewhere).unwrap(), "K"), "the packed one was emptied for a copy that had changed");
    let theirs: Vec<_> = card.files().into_iter().filter(|(_, b)| b == THEIRS).map(|(n, _)| n).collect();
    assert!(theirs.len() == 1 && !theirs[0].contains(".pui-"), "it lies where nobody looks: {theirs:?}");
}

/// The first of two moments can't get a kept name: the second one gets its own before the error is told.
#[test]
fn an_error_with_one_moment_forgets_no_other() {
    let card = Card::new();
    let s = card.open(Rotates::Yes);
    let mut i = s.inner();
    let files: Vec<_> = ["X", "Y"].map(|name| {
        let path = card.private(Kind::Out);
        card.put_bytes(&path, &packed(name));
        own(&path).unwrap()
    }).into();
    let mut failed = false;
    let hook = move |step: &'static str, _: &Path| (step == "rename" && !std::mem::replace(&mut failed, true)).then_some(libc::EIO);
    assert!(record(hook, || i.keep_all(files)).0.is_err(), "the first one's error is told");
    assert_eq!(card.kept(), [packed("Y")], "the second one was closed unseen");
}

/// Wherever an older moment goes for one that turns out to have changed, and the way back carries another program's file along
/// that isn't provably back where it was: that file ends up where the player finds it, not under a private name.
#[test]
fn a_file_carried_off_on_the_way_back_is_kept() {
    for by in ["into_slot", "release", "after_retire"] {
        let card = Card::new();
        let (from, after) = match by {
            "into_slot" => (with(&card.auto(), ".kept0"), slots::state_path(&card.base(), 0)),
            _ => (card.path(Place::Taken), card.auto()),
        };
        let s = card.open(Rotates::Yes);
        let mut i = s.inner();
        card.put_bytes(&from, &packed("A"));
        let (states, elsewhere) = (card.dir.join("states"), card.dir.join("elsewhere"));
        let (mut changed, mut said, e, f, a) = (false, false, elsewhere.clone(), from.clone(), after.clone());
        let hook = move |step: &'static str, path: &Path| {
            if step == "before_last_check" && path == a && !changed {
                changed = true;
                change(path);
            }
            // On the way back, after the last look at the name.
            if step == "rename" && path == f && changed && !e.exists() {
                let out = fs::read_dir(&states).unwrap().map(|e| e.unwrap().path()).find(|p| kind_of(p) == Some(Kind::Out)).unwrap();
                fs::rename(&out, &e).unwrap();
                fs::write(&out, THEIRS).unwrap();
            }
            // Their file goes back under the private name, and the card doesn't confirm it.
            (step == "sync_dir" && e.exists() && !std::mem::replace(&mut said, true)).then_some(libc::EIO)
        };
        let old = own(&from).unwrap();
        if by == "into_slot" {
            assert!(record(hook, || i.into_slot(old)).0.is_err(), "it was to stay");
        } else {
            card.put_bytes(&after, &packed("N"));
            let (bytes, content) = old.read(MAX_FILE as u64).unwrap();
            let known = Known::of(&bytes).unwrap();
            let there = own(&after).unwrap();
            let Confirmed::Settled(settled) = confirm(&there, &there.content().unwrap()) else { panic!("{by}") };
            record(hook, || match by {
                "release" => assert!(i.release(Moment { own: old, content, known: Some(known) }, settled).is_err(), "it was to stay"),
                _ => {
                    let done = retire(old, &known, settled);
                    assert!(matches!(done, Retired::SuccessorChanged(_, Err(Moved::Swapped(Some(_))))), "{done:?}");
                    i.after_retire(done);
                }
            });
        }
        assert!(is(&fs::read(&elsewhere).unwrap(), "A"), "{by}: emptied for one that had changed");
        let theirs: Vec<_> = card.files().into_iter().filter(|(_, b)| b == THEIRS).map(|(n, _)| n).collect();
        assert!(theirs.len() == 1 && theirs[0].contains(".kept"), "{by}: it lies where nobody looks: {theirs:?}");
    }
}

/// An attempt that came to nothing is cleared away while another program puts its own file in that place: the file ends up
/// where the player finds it, not among the empty ones.
#[test]
fn a_file_carried_off_by_the_clearing_up_is_kept() {
    let card = Card::new();
    let mut s = card.open(Rotates::Yes);
    let boot = Steered::new(s.epochs(), At::Ready);
    let attempt = s.attempt(&boot).unwrap();
    let states = card.dir.join("states");
    let (mut swapped, mut full) = (false, false);
    let hook = move |step: &'static str, path: &Path| {
        if step == "write" && !full {
            full = true;
            return Some(libc::ENOSPC);
        }
        if step == "rename" && path.parent().is_some_and(|d| d.ends_with(".pui-empty")) && !swapped {
            swapped = true;
            let name = states.join(path.file_name().unwrap().to_str().unwrap());
            fs::write(states.join("theirs.tmp"), THEIRS).unwrap();
            fs::rename(states.join("theirs.tmp"), name).unwrap();
            return None;
        }
        // It can't go back.
        (swapped && step == "rename" && kind_of(path) == Some(Kind::New)).then_some(libc::EIO)
    };
    let (done, log) = record(hook, || s.save(attempt, &boot, new("N1")));
    assert!(matches!(done, Published::Held(_)), "{done:?}");
    assert!(log.iter().any(|e| e.step == "rename" && e.path.parent().is_some_and(|d| d.ends_with(".pui-empty"))));
    assert_eq!(card.kept(), [THEIRS.to_vec()], "another program's file lies among the empty ones");
}

#[test]
fn a_moment_that_cannot_be_moved_is_loaded_in_place_twice_only() {
    let card = Card::new();
    card.put(Place::Auto, "B");
    let _fixed = on_fixed(Why::Cant("test"));
    for _ in 0..2 {
        let mut s = card.open(Rotates::Yes);
        let boot = Steered::new(s.epochs(), At::Ready);
        assert!(matches!(s.claim(&boot), Claim::InPlace(m) if m.bytes == raw("B")));
        // The process ends.
    }
    let mut s = card.open(Rotates::Yes);
    let boot = Steered::new(s.epochs(), At::Ready);
    assert!(matches!(s.claim(&boot), Claim::GivenUp));
    assert!(card.holds(&card.auto(), "B"));
    // The count is no protection: without the mark nothing is loaded in place, whatever its name.
    let taken = Card::new();
    taken.put(Place::Taken, "T");
    fs::create_dir(taken.family().held()).unwrap();
    let mut s = taken.open(Rotates::Yes);
    let boot = Steered::new(s.epochs(), At::Ready);
    assert!(matches!(s.claim(&boot), Claim::Unprotected(_)), "loaded in place without the mark");
    drop(s);
    // Another moment is not that one. A session that comes to its end counts for nothing.
    card.put(Place::Auto, "C");
    for _ in 0..4 {
        let mut s = card.open(Rotates::Yes);
        let boot = Steered::new(s.epochs(), At::Ready);
        assert_eq!(go_on(&mut s, &boot), raw("C"));
        assert!(s.attempt(&boot).is_err());
    }
}

#[test]
fn a_stuck_games_quit_gives_its_continue_back() {
    for rotates in PLAYERS {
        let card = Card::new();
        card.put(Place::Auto, "B");
        fs::write(slots::preview_path(&card.auto()), b"picture of B").unwrap();
        let time = fs::metadata(card.auto()).unwrap().modified().unwrap();
        // Also after a second try, whose moment has a kept name.
        for again in [false, true] {
            if again {
                drop({
                    let mut s = card.open(rotates);
                    let boot = Steered::new(s.epochs(), At::Ready);
                    go_on(&mut s, &boot);
                    s
                });
            }
            let mut s = card.open(rotates);
            let boot = Steered::new(s.epochs(), At::Ready);
            go_on(&mut s, &boot);
            assert!(!card.auto().exists() && s.has_continue());
            s.give_back();
            assert!(card.holds(&card.auto(), "B"));
            assert_eq!(fs::metadata(card.auto()).unwrap().modified().unwrap(), time);
            assert_eq!(fs::read(slots::preview_path(&card.auto())).unwrap(), b"picture of B");
        }
        // Not over a newer one.
        let mut s = card.open(rotates);
        let boot = Steered::new(s.epochs(), At::Ready);
        go_on(&mut s, &boot);
        assert!(matches!(save(&mut s, &boot, "N1"), Published::Done));
        s.give_back();
        assert!(card.holds(&card.auto(), "N1"));
    }
}

/// A second try that stands still may be tried once more, and a first one may anyway.
#[test]
fn a_standstill_does_not_count_against_the_moment() {
    let card = Card::new();
    card.put(Place::Taken, "B");
    for _ in 0..3 {
        let mut s = card.open(Rotates::Yes);
        let boot = Steered::new(s.epochs(), At::Ready);
        assert!(matches!(s.claim(&boot), Claim::Ready(m) if m.again && m.bytes == raw("B")));
        s.accepted();
        s.settled_behind();
        assert!(!card.path(Place::Taken).exists());
        s.rescue().offer_again();
        assert!(card.holds(&card.path(Place::Taken), "B"));
    }
}

/// Previous quit is the moment before this session's first save, however often it saves, with its own picture.
#[test]
fn previous_quit_is_the_continue_the_session_found() {
    let card = Card::new();
    for (n, before) in [("N1", None), ("N2", Some("N1")), ("N3", Some("N2"))] {
        let mut s = card.open(Rotates::Yes);
        let boot = Steered::new(s.epochs(), At::Ready);
        if before.is_some() {
            go_on(&mut s, &boot);
        }
        for name in [&format!("{n} asleep"), n] {
            assert!(matches!(save(&mut s, &boot, name), Published::Done));
            assert_eq!(fs::read(slots::preview_path(&card.auto())).unwrap(), format!("picture of {name}").as_bytes());
        }
        let prev = card.path(Place::Prev);
        assert_eq!(s.previous_kept(), before.is_some());
        if let Some(before) = before {
            assert!(card.holds(&prev, before), "{n}");
            assert_eq!(fs::read(slots::preview_path(&prev)).unwrap(), format!("picture of {before}").as_bytes());
        }
        assert_eq!(card.files().iter().filter(|(_, b)| Known::of(b).is_ok()).count(), 1 + usize::from(before.is_some()), "nothing else is left");
    }
}

#[test]
fn a_moment_loaded_from_the_menu_needs_its_mark_too() {
    let card = Card::new();
    card.put(Place::Auto, "B");
    let mut s = card.open(Rotates::No);
    let boot = Steered::new(s.epochs(), At::Ready);
    s.leave();
    let fails = |step: &'static str, _: &Path| (step == "rename").then_some(libc::EIO);
    assert!(record(fails, || s.before_load(&card.auto())).0.is_err());
    assert!(s.before_load(&slots::state_path(&card.base(), 0)).is_ok(), "a slot has nothing to do with it");
    let handover = s.before_load(&card.auto()).unwrap_or_else(|b| panic!("{b}"));
    assert_eq!(fs::read(card.family().held()).unwrap(), MARK);
    // The core refuses it: a later save doesn't clear it away.
    handover.done(false);
    assert!(card.family().held().exists());
    assert!(matches!(save(&mut s, &boot, "N1"), Published::Done));
    assert!(card.holds(&card.auto(), "N1") && card.kept() == [packed("B")]);
    assert!(!card.family().held().exists());
}

#[test]
fn only_the_names_of_a_continue_are_guarded() {
    let base = Path::new("/x/Game.pstate.auto of mine");
    let auto = slots::auto_path(base);
    for suffix in ["", ".taken", ".taken.retry", ".prev", ".prev.new", ".held", ".kept0", ".kept12"] {
        assert!(is_guarded(&with(&auto, suffix)), "{suffix}");
        assert!(suffix == ".held" || is_guarded(&with(&crate::state_file::legacy_path(&auto).unwrap(), suffix)), "raw {suffix}");
    }
    assert!(is_guarded(&private_path(&auto, Kind::New).unwrap()));
    for path in [slots::state_path(base, 0), slots::undo_path(base), slots::preview_path(&auto), with(&auto, ".kept"), with(&auto, ".kept1x"), with(&auto, ".parked-1")] {
        assert!(!is_guarded(&path), "{}", path.display());
    }
}
