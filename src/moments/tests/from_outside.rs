//! A Continue that comes from elsewhere (`outside`): first the gate itself with every step disturbed, then [`check`], which
//! every writer that replaces one goes through with its own way in (RomM, the mirror, a backup, the web companion, a sync
//! conflict).

use super::*;
use crate::moments::outside::{self, Exclusion, Installed, Way};
use crate::save_copy::GameLock;
use std::any::Any;
use std::sync::{Arc, Mutex};

const WAYS: [Way; 2] = [Way::Follows, Way::Replaces];

impl Card {
    fn lock(&self) -> GameLock {
        outside::lock(&self.dir.join("data"), &self.base()).unwrap().expect("nobody has it")
    }

    pub(super) fn decide(&self) -> io::Result<outside::Seen> {
        let lock = outside::lock(&self.dir.join("data"), &self.base())?.expect("nobody has it");
        let exclusion = Exclusion::of(&lock);
        outside::glance(&self.base(), &exclusion)?.load()
    }

    pub(super) fn bring(&self, seen: outside::Seen, name: &str, way: Way) -> Installed {
        match outside::lock(&self.dir.join("data"), &self.base()) {
            Ok(lock) => outside::replace(seen, &Exclusion::of(&lock.expect("nobody has it")), Packed::from_file(packed(name), None).unwrap(), way),
            Err(e) => Installed::Nothing(e.into()),
        }
    }

    pub(super) fn with_two() -> Card {
        let card = Card::new();
        card.put(Place::Prev, "P");
        card.put(Place::Auto, "A");
        card
    }
}

/// The steps that change a folder or a file in it.
fn moves(log: &[crate::fsutil::owned::steps::Entry]) -> Vec<&'static str> {
    log.iter().map(|e| e.step).filter(|s| ["rename", "empty", "open_to_empty", "make", "make_dir", "write"].contains(s)).collect()
}

/// Every step of a decision and the change that follows from it, with every fault there is, for both ways.
#[test]
fn a_moment_from_elsewhere_cut_and_disturbed_at_every_step() {
    for way in WAYS {
        for marked in [false, true] {
            let set = || {
                let card = Card::with_two();
                if marked {
                    card.put_bytes(&card.family().held(), MARK);
                }
                card
            };
            let run = |card: &Card| match card.decide() {
                Ok(seen) => Some(card.bring(seen, "C", way)),
                Err(_) => None,
            };
            let undisturbed = set();
            let (done, log) = record(|_, _| None, || run(&undisturbed));
            assert!(matches!(done, Some(Installed::Done)), "{way:?} {marked}: {done:?}");
            assert!(log.len() >= 40, "{} steps", log.len());
            let rotates = way == Way::Follows && !marked;
            for fault in FAULTS {
                for at in 0..log.len() {
                    if matches!(fault, Fault::Once(_) | Fault::From(_)) && !CALLS.contains(&log[at].step) {
                        continue;
                    }
                    // Another program is among the moments, not at pocket-ui's own locks.
                    let there = log[at].path.starts_with(undisturbed.dir.join("states"));
                    if !there && matches!(fault, Fault::Puts | Fault::Adds | Fault::Changes(_)) {
                        continue;
                    }
                    let what = format!("{way:?}, marked {marked}, {fault:?} at step {at}, {} of {}", log[at].step, log[at].path.display());
                    let card = set();
                    let before = card.files();
                    let other = Rc::new(RefCell::new(Other::default()));
                    let (o, mut n) = (other.clone(), 0);
                    let hook = move |step: &'static str, path: &Path| {
                        n += 1;
                        match fault {
                            Fault::From(e) if n > at && CHANGES.contains(&step) => return Some(e),
                            _ if n != at + 1 => {}
                            Fault::End => std::panic::resume_unwind(Box::new("the process ends")),
                            Fault::Once(e) => return Some(e),
                            fault => {
                                o.borrow_mut().act(fault, step, path);
                            }
                        }
                        None
                    };
                    let ran = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| record(hook, || run(&card))));
                    assert_eq!(ran.is_err(), fault == Fault::End, "{what}");
                    let other = other.borrow();
                    let alone = !matches!(fault, Fault::Puts | Fault::Adds | Fault::Changes(_));
                    if !alone && other.wrote.is_empty() {
                        continue;
                    }
                    let list = || format!("{what}: {ran:?}\n{:#?}", card.files().iter().map(|(n, b)| format!("{n}: {}", String::from_utf8_lossy(&b[..b.len().min(8)]))).collect::<Vec<_>>());
                    assert!(card.has("A") || other.took("A"), "the one that lay there is gone: {}", list());
                    let may_go = rotates && (card.holds(&card.auto(), "C") || other.took("C")) && (card.holds(&card.path(Place::Prev), "A") || other.took("A"));
                    assert!(card.has("P") || other.took("P") || may_go, "Previous quit is gone: {}", list());
                    if !rotates {
                        assert!(card.holds(&card.path(Place::Prev), "P") || other.took("P"), "Previous quit was touched: {}", list());
                    }
                    for bytes in &other.wrote {
                        let there = card.has_bytes(bytes) || fault == Fault::Adds && card.files().iter().any(|(_, b)| b.starts_with(bytes));
                        assert!(there, "what another program wrote is gone: {}", list());
                    }
                    if let Ok((done, log)) = &ran {
                        match done {
                            Some(Installed::Done) => assert!(card.holds(&card.auto(), "C") || other.took("C"), "called done: {}", list()),
                            Some(Installed::Late) | None => {
                                assert_eq!(moves(log), [""; 0], "{}", list());
                                assert!(!alone || card.files() == before, "{}", list());
                            }
                            // A core got none of them: the Continue is the one from before, or the new one.
                            _ => {}
                        }
                    }
                    // The next start goes on from one of the two, and its sessions save as ever.
                    if alone {
                        // Looked at before the start: that one puts a kept moment into a free slot.
                        let between = !rotates && !card.auto().exists() && card.kept().contains(&packed("A"));
                        let mut s = card.open(Rotates::Yes);
                        let boot = Steered::new(s.epochs(), At::Ready);
                        let on = next_start(&mut s, &boot);
                        let done = matches!(&ran, Ok((Some(Installed::Done), _)));
                        let right = on == Some(raw("C")) || !done && (on == Some(raw("A")) || on.is_none() && between);
                        assert!(right, "went on from the wrong moment: {}", list());
                        assert!(matches!(save(&mut s, &boot, "N1"), Published::Done), "{}", list());
                        drop(s);
                        // This Quit makes the one it went on from Previous quit, in the place of the one before.
                        let prev = card.path(Place::Prev);
                        let kept = match on {
                            Some(on) if on == raw("C") => card.holds(&prev, "C") && (rotates || card.has("A")),
                            Some(_) => card.holds(&prev, "A"),
                            None => card.has("A") && card.holds(&prev, "P"),
                        };
                        assert!(kept, "after the next Quit: {}", list());
                    }
                }
            }
        }
    }
}

/// What the next start goes on from. None: no Continue lies there. That is so only between the two moves of a writer that puts
/// the old one under a kept name, and the player finds it there.
fn next_start(s: &mut Session, boot: &dyn Boot) -> Option<Vec<u8>> {
    match s.claim(boot) {
        Claim::Ready(m) | Claim::InPlace(m) => {
            s.accepted();
            s.settled_behind();
            Some(m.bytes)
        }
        Claim::Nothing => None,
        other => panic!("the next start: {other:?}"),
    }
}

/// What lies there changes between the decision and the change: nothing moves, and the next decision knows it.
#[test]
fn a_late_download_never_wins() {
    for way in WAYS {
        for (what, change) in changes() {
            let card = Card::with_two();
            let seen = card.decide().unwrap();
            change(&card.base());
            let before = tree(&card.base());
            let (done, log) = record(|_, _| None, || card.bring(seen, "C", way));
            assert!(matches!(done, Installed::Late), "{way:?}, {what}: {done:?}");
            assert_eq!(moves(&log), [""; 0], "{way:?}, {what}");
            assert!(tree(&card.base()) == before, "{way:?}, {what}");
            // Decided again, it goes in.
            let done = card.bring(card.decide().unwrap(), "C", way);
            assert!(matches!(done, Installed::Done), "{way:?}, {what}: {done:?}");
        }
    }
}

/// A card that doesn't say what lies under a name, from the beginning or since the decision: that name isn't taken for free.
#[test]
fn a_name_that_cannot_be_looked_at_stops_everything() {
    for way in WAYS {
        for which in 0..3 {
            for since in [false, true] {
                let card = Card::with_two();
                let kept = card.family().free_kept(true).unwrap();
                card.put_bytes(&kept, &packed("K"));
                let path = [card.auto(), card.path(Place::Prev), kept][which].clone();
                let before = card.files();
                let what = format!("{way:?}, {}, since the decision: {since}", path.display());
                let seen = since.then(|| card.decide().unwrap());
                let hook = move |step: &'static str, p: &Path| (step == "look" && *p == *path).then_some(libc::EIO);
                let (done, log) = record(hook, || match seen.map_or_else(|| card.decide(), Ok) {
                    Ok(seen) => Some(card.bring(seen, "C", way)),
                    Err(_) => None,
                });
                let stopped = if since { matches!(done, Some(Installed::Late)) } else { done.is_none() };
                assert!(stopped && moves(&log).is_empty(), "went on past a name it couldn't look at: {what}: {done:?}");
                assert!(card.files() == before, "{what}");
            }
        }
    }
}

/// Another program writes into Previous quit after the last comparison before the change, at every step up to the one that
/// looks at it for the last time: its bytes are kept, in the file and in a new one.
#[test]
fn a_previous_quit_that_changes_during_the_change_is_kept() {
    for way in WAYS {
        let card = Card::with_two();
        let seen = card.decide().unwrap();
        let (_, log) = record(|_, _| None, || card.bring(seen, "C", way));
        // The names are compared again before anything is made: from there on.
        let first = log.iter().position(|e| ["make", "make_dir"].contains(&e.step)).unwrap();
        for swapped in [false, true] {
            for at in first..log.len() {
                let card = Card::with_two();
                let prev = card.path(Place::Prev);
                let file = File::options().read(true).write(true).open(&prev).unwrap();
                let time = file.metadata().unwrap().modified().unwrap();
                let seen = card.decide().unwrap();
                let (q, late) = (packed("Q"), Rc::new(std::cell::Cell::new(false)));
                let (bytes, l, mut n, mut compared) = (q.clone(), late.clone(), 0, false);
                let old = file.metadata().unwrap().ino();
                let hook = move |step: &'static str, path: &Path| {
                    n += 1;
                    let is_old = fs::metadata(path).is_ok_and(|m| m.ino() == old);
                    // The same length and the same time: only reading it tells.
                    compared |= is_old && step == "after_first_old_block";
                    if n == at + 1 {
                        l.set(compared);
                        if swapped {
                            let beside = prev.with_file_name("theirs.tmp");
                            fs::write(&beside, &bytes).unwrap();
                            fs::rename(&beside, &prev).unwrap();
                        } else if !compared {
                            file.write_all_at(&bytes, 0).unwrap();
                            file.set_modified(time).unwrap();
                        }
                    }
                    None
                };
                let (done, _) = record(hook, || card.bring(seen, "C", way));
                let what = format!("{way:?}, swapped {swapped}, step {at} {}: {done:?}", log[at].step);
                assert!(card.has("A") || swapped && way == Way::Follows, "{what}");
                assert!(late.get() && !swapped || card.has_bytes(&q), "what came later is gone: {what}");
                if way == Way::Replaces {
                    assert!(card.holds(&card.path(Place::Prev), "Q"), "{what}");
                }
            }
        }
    }
}

/// The new Continue has its name and the card didn't confirm it, or another program writes into it before the last look:
/// nothing older goes for it, and it isn't called done.
#[test]
fn a_changed_successor_is_never_confirmed() {
    let write = |path: &Path| {
        let mut b = fs::read(path).unwrap();
        let n = b.len() / 2;
        let time = fs::metadata(path).unwrap().modified().unwrap();
        b[n] ^= 0xff;
        let f = File::options().write(true).open(path).unwrap();
        f.write_all_at(&b, 0).unwrap();
        f.set_modified(time).unwrap();
        b
    };
    for way in WAYS {
        // The folder's sync fails right after the new one got its name.
        let card = Card::with_two();
        let (seen, auto) = (card.decide().unwrap(), card.auto());
        let mut there = false;
        let hook = move |step: &'static str, path: &Path| {
            there |= step == "sync_file" && path == auto;
            (there && ["sync_dir", "sync_fs"].contains(&step)).then_some(libc::EIO)
        };
        let (done, log) = record(hook, || card.bring(seen, "C", way));
        assert!(matches!(done, Installed::Unconfirmed(_)), "{way:?}: {done:?}");
        assert!(card.has("A") && card.has("P") && !log.iter().any(|e| e.step == "empty" && e.errno == 0), "{way:?}");
        let theirs = write(&card.auto());
        // The next attempt meets the changed one.
        let done = card.bring(card.decide().unwrap(), "D", way);
        assert!(matches!(done, Installed::Done), "{way:?}: {done:?}");
        assert!(card.holds(&card.auto(), "D") && card.has("A") && card.has("P") && card.kept().contains(&theirs), "{way:?}");
    }
    // Where an older one goes, up to the last look at the one that takes its place.
    let card = Card::with_two();
    let seen = card.decide().unwrap();
    let theirs = Rc::new(RefCell::new(None));
    let t = theirs.clone();
    let hook = move |step: &'static str, path: &Path| {
        if step == "before_last_check" && t.borrow().is_none() {
            *t.borrow_mut() = Some(write(path));
        }
        None
    };
    let (_, _) = record(hook, || card.bring(seen, "C", Way::Follows));
    let theirs = theirs.borrow_mut().take().expect("Previous quit was to go");
    assert!(card.has("P") && card.has_bytes(&theirs), "the old one went for a successor that changed");
}

/// A writer that isn't told that a game runs: the player's own process has the lock.
#[test]
fn nothing_is_read_or_changed_while_the_game_runs() {
    let card = Card::with_two();
    let data = card.dir.join("data");
    let held = card.lock();
    let before = card.files();
    assert!(outside::lock(&data, &card.base()).unwrap().is_none());
    assert!(matches!(outside::decide(&data, &card.auto(), |_| panic!("read while a game runs")).unwrap(), outside::Decided::Busy));
    drop(held);
    let outside::Decided::Go(ticket) = outside::decide(&data, &card.auto(), |_| true).unwrap() else { panic!("free") };
    let held = card.lock();
    assert!(matches!(outside::bring(&data, ticket, packed("C"), None), Installed::Late));
    assert!(card.files() == before, "something moved while the game ran");
    // Another game's lock opens nothing.
    let other = outside::lock(&data, &card.dir.join("states/Other")).unwrap().unwrap();
    assert!(outside::glance(&card.base(), &Exclusion::of(&other)).is_err());
    drop(held);
}

// ---- A game's files under another name ------------------------------------------------------------------------------

/// A game with everything a family can have, `marked`: the Continue was found under its mark.
fn whole_family(marked: bool) -> Card {
    let card = Card::with_two();
    let f = card.family();
    card.put_bytes(&f.free_kept(true).unwrap(), &packed("K1"));
    card.put_bytes(&f.free_kept(false).unwrap(), &raw("K2"));
    card.put_bytes(&card.private(Kind::New), b"half of somebody's");
    card.put_bytes(&card.private(Kind::Out), &packed("O"));
    card.put_bytes(&picture_of(&card.auto()).unwrap(), b"picture of A");
    crate::slots::battery_unsaved(&card.auto(), true);
    if marked {
        card.put(Place::Retry, "R");
        card.put_bytes(&f.held(), MARK);
    }
    card
}

fn move_all(card: &Card, to: &Family, taken: outside::IfTaken) -> Result<outside::MovedTo, Blocked> {
    let locks = outside::lock_all(&card.dir.join("data"), &[&card.base(), &to.base]).unwrap().unwrap();
    let of = |base: &Path| locks.iter().map(Exclusion::of).find(|x| x.covers(base)).unwrap();
    card.family().move_to(to, taken, &of(&card.base()), &of(&to.base))
}

/// Everything of a game goes to its new name byte for byte, also when the process ends at any step and it is done again. The
/// mark lies at both names before the Continue moves.
#[test]
fn a_family_moves_whole() {
    use outside::{IfTaken, MovedTo};
    for marked in [false, true] {
        let card = whole_family(marked);
        let to = Family::of(&card.dir.join("states/Other"));
        let before: Vec<Vec<u8>> = card.files().into_iter().filter(|f| f.1 != MARK && !f.0.starts_with(".pui-probe-")).map(|f| f.1).collect();
        let (from, there, seen) = (card.family(), to.clone(), Rc::new(RefCell::new(Vec::new())));
        let (s, auto) = (seen.clone(), card.auto());
        let hook = move |step: &'static str, path: &Path| {
            if step == "rename" && path == there.auto() {
                s.borrow_mut().push([&from, &there].map(|f| holds(&f.held(), MARK)));
                assert!(auto.exists());
            }
            None
        };
        let (done, log) = record(hook, || move_all(&card, &to, IfTaken::Leave));
        assert!(matches!(done, Ok(MovedTo::Done(_))), "{done:?}");
        assert_eq!(*seen.borrow(), [[true, true]], "the Continue moved without its mark at both names");
        let check = |card: &Card, what: &str| {
            let files = card.files();
            for bytes in &before {
                assert!(files.iter().any(|f| f.1 == *bytes), "{what}: {}", String::from_utf8_lossy(&bytes[..8.min(bytes.len())]));
            }
        };
        let moved = |card: &Card, what: &str| {
            check(card, what);
            assert!(card.holds(&to.auto_in(card), "A") && card.holds(&to.name_in(card, Place::Prev), "P"), "{what}");
            let along = ["Other.pstate.auto.z.png", "Other.pstate.auto.z.battery-unsaved"];
            assert!(along.iter().all(|n| card.files().iter().any(|f| f.0 == *n)), "{what}: what belongs to the Continue isn't with it");
            for (name, bytes) in card.files() {
                let old = name.starts_with("Game.") || name.starts_with(".pui-") && kind_of(Path::new(&name)) != Some(Kind::Mark) && !bytes.is_empty() && family_of(name.as_ref()) == family_of("Game.pstate.auto.z".as_ref());
                assert!(!old || bytes == MARK, "{what}: {name} was left behind");
            }
        };
        moved(&card, "undisturbed");
        assert_eq!(to.held().exists(), marked);
        assert!(!card.family().held().exists());
        for at in 0..log.len() {
            let card = whole_family(marked);
            let to = Family::of(&card.dir.join("states/Other"));
            let mut n = 0;
            let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                record(
                    move |_, _| {
                        n += 1;
                        if n == at + 1 {
                            std::panic::resume_unwind(Box::new("the process ends"));
                        }
                        None
                    },
                    || move_all(&card, &to, IfTaken::Leave),
                )
            }));
            let what = format!("marked {marked}, cut at step {at}, {} of {}", log[at].step, log[at].path.display());
            assert!(ended.is_err(), "{what}");
            check(&card, &what);
            // A Continue that was found under its mark is never without one.
            if marked {
                let place = if card.auto().exists() { card.family() } else { to.clone() };
                assert!(holds(&place.held(), MARK), "{what}");
            }
            let again = move_all(&card, &to, IfTaken::Leave);
            assert!(matches!(again, Ok(MovedTo::Done(_))), "{what}: {again:?}");
            moved(&card, &what);
        }
        // The new name has a moment of its own.
        let card = whole_family(marked);
        let to = Family::of(&card.dir.join("states/Other"));
        card.put_bytes(&to.name(true, Place::Prev), &packed("theirs"));
        let before = card.files();
        let (done, log) = record(|_, _| None, || move_all(&card, &to, IfTaken::Leave));
        assert!(matches!(done, Ok(MovedTo::Taken)), "{done:?}");
        assert!(card.files() == before && moves(&log).is_empty());
    }
}

impl Family {
    fn name_in(&self, card: &Card, place: Place) -> PathBuf {
        Family::of(&card.dir.join("states").join(self.base.file_name().unwrap())).name(true, place)
    }

    fn auto_in(&self, card: &Card) -> PathBuf {
        self.name_in(card, Place::Auto)
    }
}

/// A playlist gets copies of its first disc's moments: that one keeps every byte, whatever happens, and the copy of a
/// Continue has its mark before it has its name.
#[test]
fn copies_for_another_name_leave_the_first_one_alone() {
    let run = |card: &Card| {
        let to = Family::of(&card.dir.join("states/Other"));
        let locks = outside::lock_all(&card.dir.join("data"), &[&card.base(), &to.base]).unwrap().unwrap();
        let of = |base: &Path| locks.iter().map(Exclusion::of).find(|x| x.covers(base)).unwrap();
        card.family().copy_for(&to, &of(&card.base()), &of(&to.base))?.publish()
    };
    for marked in [false, true] {
        let set = || {
            let card = whole_family(marked);
            fs::remove_file(picture_of(&card.auto()).unwrap()).unwrap();
            card
        };
        let card = set();
        let before = card.files();
        let (done, log) = record(|_, _| None, || run(&card));
        assert_eq!(done.unwrap(), if marked { 5 } else { 4 });
        let to = Family::of(&card.dir.join("states/Other"));
        assert!(before.iter().all(|f| card.files().contains(f)));
        assert!(card.holds(&to.auto(), "A") && card.holds(&to.name(true, Place::Prev), "P"));
        assert_eq!(to.held().exists(), marked, "the copy of a marked one is marked");
        assert_eq!(crate::frozen_phone::kept(&to.base).len(), 2);
        for at in 0..log.len() {
            for fault in [Fault::End, Fault::Once(libc::EIO), Fault::From(libc::ENOSPC)] {
                if fault != Fault::End && !CALLS.contains(&log[at].step) {
                    continue;
                }
                let card = set();
                let before = card.files();
                let to = Family::of(&card.dir.join("states/Other"));
                let mut n = 0;
                let _ = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    record(
                        move |step, _| {
                            n += 1;
                            match fault {
                                Fault::End if n == at + 1 => std::panic::resume_unwind(Box::new("the process ends")),
                                Fault::Once(e) if n == at + 1 => Some(e),
                                Fault::From(e) if n > at && CHANGES.contains(&step) => Some(e),
                                _ => None,
                            }
                        },
                        || run(&card).is_ok(),
                    )
                }));
                let what = format!("marked {marked}, {fault:?} at step {at}, {} of {}", log[at].step, log[at].path.display());
                assert!(before.iter().all(|f| card.files().contains(f)), "{what}");
                assert!(!marked || !to.auto().exists() || holds(&to.held(), MARK), "{what}");
            }
        }
    }
}

/// The save history puts a Continue away for the player: whole under its new name after every step, never on its way
/// without its mark, and nothing else of the game moves.
#[test]
fn a_parked_continue_is_whole_after_every_step() {
    let run = |card: &Card| {
        let lock = card.lock();
        outside::park_at(&card.base(), &card.auto(), &card.base().with_file_name("Game.parked-1.pstate.auto.z"), &Exclusion::of(&lock))
    };
    let set = Card::with_two;
    let card = set();
    let (h, a, marked) = (card.family().held(), card.auto(), Rc::new(std::cell::Cell::new(false)));
    let m = marked.clone();
    let hook = move |step: &'static str, path: &Path| {
        if step == "rename" && a.exists() && path.to_string_lossy().contains("parked-1") {
            m.set(holds(&h, MARK));
        }
        None
    };
    let (done, log) = record(hook, || run(&card));
    assert!(done.is_ok() && marked.get(), "the Continue moved without its mark: {done:?}");
    assert!(!card.auto().exists() && !card.family().held().exists());
    assert!(card.holds(&card.base().with_file_name("Game.parked-1.pstate.auto.z"), "A") && card.holds(&card.path(Place::Prev), "P"));
    for at in 0..log.len() {
        let card = set();
        let mut n = 0;
        let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            record(
                move |_, _| {
                    n += 1;
                    if n == at + 1 {
                        std::panic::resume_unwind(Box::new("the process ends"));
                    }
                    None
                },
                || run(&card).is_ok(),
            )
        }));
        assert!(ended.is_err() && card.has("A") && card.holds(&card.path(Place::Prev), "P"), "cut at step {at}, {}", log[at].step);
    }
}

// ---- Every writer ---------------------------------------------------------------------------------------------------

/// One writer from outside, ready to run once.
pub(crate) struct Route {
    /// Its folders, for as long as it runs.
    pub keep: Box<dyn Any>,
    /// The game's moments.
    pub base: PathBuf,
    /// pocket-ui's own folder, where the locks are.
    pub data: PathBuf,
    /// The one that lay there becomes Previous quit.
    pub rotates: bool,
    pub source: Source,
    /// Whether the moment came.
    pub run: Box<dyn FnOnce() -> bool>,
}

pub(crate) type Change = Box<dyn FnOnce() + Send>;

/// Where the writer gets the moment from, once it has decided: there a test lets something happen in between.
pub(crate) enum Source {
    /// It reads the file this is true for.
    File(Box<dyn Fn(&Path) -> bool>),
    /// Whoever delivers it runs what it is given first.
    Delivers(Box<dyn FnOnce(Change)>),
}

/// Makes the writer: `set` lays what is to lie there at the game's names, older than the new moment, whose file is `file`.
pub(crate) type Make<'a> = &'a dyn Fn(&dyn Fn(&Path), &[u8]) -> Route;

/// When what lies there was written; the moment that comes is newer (2025 on).
const OLD: u64 = 1_720_000_000;

fn lay(path: &Path, bytes: &[u8], at: u64) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
    File::options().write(true).open(path).unwrap().set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(at)).unwrap();
}

fn two(base: &Path) {
    let f = Family::of(base);
    lay(&f.name(true, Place::Prev), &packed("P"), OLD);
    lay(&f.name(true, Place::Auto), &packed("A"), OLD + 100);
}

/// Everything in the folder of `base` and below: name, content and time.
fn tree(base: &Path) -> Vec<(PathBuf, Vec<u8>, SystemTime)> {
    fn walk(dir: &Path, out: &mut Vec<(PathBuf, Vec<u8>, SystemTime)>) {
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            if e.file_type().unwrap().is_dir() {
                walk(&e.path(), out);
            } else {
                out.push((e.path(), fs::read(e.path()).unwrap(), e.metadata().unwrap().modified().unwrap()));
            }
        }
    }
    let mut out = Vec::new();
    walk(base.parent().unwrap(), &mut out);
    out.sort();
    out
}

type Named = (&'static str, Box<dyn Fn(&Path) + Send + Sync>);

/// What another program can do to the moments of the game at a base while something is fetched.
fn changes() -> Vec<Named> {
    let mut all: Vec<Named> = Vec::new();
    for (place, label) in [(Place::Auto, "Continue"), (Place::Prev, "Previous quit")] {
        let at = move |base: &Path| Family::of(base).name(true, place);
        let named = |what: &str| -> &'static str { Box::leak(format!("{label} {what}").into_boxed_str()) };
        all.push((named("written into, same length and time"), Box::new(move |base| {
            let path = at(base);
            let time = fs::metadata(&path).unwrap().modified().unwrap();
            let q = packed("Q");
            assert_eq!(q.len() as u64, fs::metadata(&path).unwrap().len());
            let f = File::options().write(true).open(&path).unwrap();
            f.write_all_at(&q, 0).unwrap();
            f.set_modified(time).unwrap();
        })));
        all.push((named("replaced by a new file"), Box::new(move |base| {
            let (path, beside) = (at(base), base.with_file_name("theirs.tmp"));
            let time = fs::metadata(&path).unwrap().modified().unwrap();
            fs::write(&beside, packed("Q")).unwrap();
            File::options().write(true).open(&beside).unwrap().set_modified(time).unwrap();
            fs::rename(&beside, &path).unwrap();
        })));
        all.push((named("gone"), Box::new(move |base| fs::remove_file(at(base)).unwrap())));
    }
    all.push(("a kept moment appeared", Box::new(|base| lay(&Family::of(base).free_kept(true).unwrap(), &packed("Q"), OLD))));
    all.push(("the mark appeared", Box::new(|base| lay(&Family::of(base).held(), MARK, OLD))));
    all
}

/// Runs `route` with `change` between its decision and the source, and `hook` at every step.
fn drive(route: Route, change: Option<Change>, mut hook: impl FnMut(&'static str, &Path) -> Option<i32> + 'static) -> (bool, Vec<crate::fsutil::owned::steps::Entry>, Box<dyn Any>) {
    let Route { keep, source, run, .. } = route;
    let mut waiting = None;
    match (source, change) {
        (Source::File(is), Some(change)) => waiting = Some((is, change)),
        (Source::Delivers(give), Some(change)) => give(change),
        _ => {}
    }
    let (came, log) = record(
        move |step, path| {
            if step == "open" && waiting.as_ref().is_some_and(|(is, _)| is(path)) {
                waiting.take().unwrap().1();
            }
            hook(step, path)
        },
        run,
    );
    (came, log, keep)
}

/// The steps in the game's folder that change something.
fn moved(log: &[crate::fsutil::owned::steps::Entry], base: &Path) -> Vec<String> {
    let dir = base.parent().unwrap();
    log.iter().filter(|e| e.path.starts_with(dir) && !moves(std::slice::from_ref(*e)).is_empty()).map(|e| format!("{} {}", e.step, e.path.display())).collect()
}

/// Every promise of a writer that replaces a Continue, with its own way in.
pub(crate) fn check(label: &str, make: Make) {
    an_unchanged_one_goes_in(label, make);
    contents_compare_but_never_go(label, make);
    a_change_meanwhile_stops_everything(label, make);
    nothing_changes_before_it_may(label, make);
    previous_quit_changes_later(label, make);
    cut_after_every_step(label, make);
}

fn new_file() -> Vec<u8> {
    packed("C")
}

fn at(base: &Path, place: Place) -> PathBuf {
    Family::of(base).name(true, place)
}

pub(super) fn holds(path: &Path, bytes: &[u8]) -> bool {
    fs::read(path).is_ok_and(|b| b == bytes)
}

fn kept_at(base: &Path) -> Vec<Vec<u8>> {
    crate::frozen_phone::kept(base).iter().map(|p| fs::read(p).unwrap()).collect()
}

fn an_unchanged_one_goes_in(label: &str, make: Make) {
    for marked in [false, true] {
        let route = make(
            &|base| {
                two(base);
                if marked {
                    lay(&Family::of(base).held(), MARK, OLD);
                }
            },
            &new_file(),
        );
        let (base, rotates) = (route.base.clone(), route.rotates && !marked);
        let held = Family::of(&base).held();
        let (auto, h, unmarked) = (at(&base, Place::Auto), held.clone(), Rc::new(std::cell::Cell::new(0)));
        let (u, mut first) = (unmarked.clone(), true);
        let ino = fs::metadata(&auto).unwrap().ino();
        let (came, log, _keep) = drive(route, None, move |step, to| {
            // The one that lies there moves once, and by then its mark lies beside it.
            let probe = to.to_string_lossy().contains(".pui-probe-");
            if step == "rename" && first && !probe && *to != *h && fs::metadata(&auto).is_ok_and(|m| m.ino() == ino) && kind_of(to) != Some(Kind::Mark) {
                first = false;
                u.set(if holds(&h, MARK) { 1 } else { 2 });
            }
            None
        });
        let what = format!("{label}, marked {marked}: {:#?}", tree(&base).iter().map(|(p, b, _)| format!("{}: {}", p.display(), b.len())).collect::<Vec<_>>());
        assert!(came, "{what}");
        assert!(holds(&at(&base, Place::Auto), &new_file()), "{what}");
        assert_eq!(unmarked.get(), 1, "moved without its mark: {what}");
        assert!(log.iter().any(|e| e.step == "sync_file" && e.path == held) || marked, "{what}");
        if rotates {
            assert!(holds(&at(&base, Place::Prev), &packed("A")), "{what}");
            assert!(kept_at(&base).is_empty() && !tree(&base).iter().any(|f| f.1 == packed("P")), "{what}");
            // Its successor was read back under its new name before the older one went.
            let empty = log.iter().position(|e| e.step == "empty").expect("Previous quit made way");
            let prev = at(&base, Place::Prev);
            assert!(log[..empty].iter().any(|e| e.step == "sync_file" && e.path == prev), "{what}");
        } else {
            assert_eq!(kept_at(&base), [packed("A")], "the old one has no kept name: {what}");
            assert!(holds(&at(&base, Place::Prev), &packed("P")), "{what}");
            assert!(!moved(&log, &base).iter().any(|m| m.ends_with(".prev")), "{what}");
        }
        assert!(!held.exists(), "the mark is parked: {what}");
        // Beside the moments only the parked mark and empty files are left.
        let ours = [new_file(), packed("A"), packed("P")];
        for (path, bytes, _) in tree(&base) {
            let private = kind_of(&path).is_some() || path.components().any(|c| c.as_os_str() == ".pui-empty");
            assert!(!private || bytes.is_empty() || bytes == MARK || !ours.contains(&bytes), "{}: {what}", path.display());
        }
    }
}

fn contents_compare_but_never_go(label: &str, make: Make) {
    let mut damaged = packed("X");
    let middle = damaged.len() - 3;
    damaged[middle] ^= 0xff;
    let short = packed("X")[..40].to_vec();
    let mut newer = packed("X");
    newer[6] = 9;
    for (what, bytes) in [("raw", raw("R")), ("of another version", newer), ("damaged", damaged), ("cut off", short)] {
        for place in [Place::Auto, Place::Prev] {
            let set = |base: &Path| {
                two(base);
                lay(&at(base, place), &bytes, OLD);
            };
            let route = make(&set, &new_file());
            let (base, rotates) = (route.base.clone(), route.rotates);
            let (came, log, _keep) = drive(route, None, |_, _| None);
            let what = format!("{label}, {place:?} {what}: {:#?}", tree(&base).iter().map(|(p, b, _)| format!("{}: {}", p.display(), b.len())).collect::<Vec<_>>());
            assert!(came && holds(&at(&base, Place::Auto), &new_file()), "{what}");
            if place == Place::Auto || rotates {
                assert_eq!(kept_at(&base), [bytes.clone()], "{what}");
            } else {
                assert_eq!(kept_at(&base), [packed("A")], "{what}");
            }
            if place == Place::Auto {
                assert!(holds(&at(&base, Place::Prev), &packed("P")), "{what}");
            } else if !rotates {
                assert!(holds(&at(&base, Place::Prev), &bytes), "{what}");
            }
            assert!(!log.iter().any(|e| e.step == "empty" && e.errno == 0), "{what}");

            // One byte of it changes meanwhile, with its time as it was.
            let route = make(&set, &new_file());
            let base = route.base.clone();
            let path = at(&base, place);
            let changed = move || {
                let time = fs::metadata(&path).unwrap().modified().unwrap();
                let mut b = fs::read(&path).unwrap();
                let n = b.len() - 1;
                b[n] ^= 1;
                let f = File::options().write(true).open(&path).unwrap();
                f.write_all_at(&b, 0).unwrap();
                f.set_modified(time).unwrap();
            };
            let after = Arc::new(Mutex::new(Vec::new()));
            let (a, b) = (after.clone(), base.clone());
            let (came, log, _keep) = drive(route, Some(Box::new(move || {
                changed();
                *a.lock().unwrap() = tree(&b);
            })), |_, _| None);
            assert!(!came && !after.lock().unwrap().is_empty() && tree(&base) == *after.lock().unwrap(), "it went in over a change: {what}");
            assert_eq!(moved(&log, &base), [""; 0], "{what}");
        }
    }
}

fn a_change_meanwhile_stops_everything(label: &str, make: Make) {
    let mut all: Vec<(&str, Box<dyn Fn(&Path)>, Box<dyn Fn(&Path) + Send + Sync>)> = Vec::new();
    for (what, change) in changes() {
        all.push((what, Box::new(two), change));
    }
    all.push(("Previous quit appeared", Box::new(|base| lay(&at(base, Place::Auto), &packed("A"), OLD)), Box::new(|base| lay(&at(base, Place::Prev), &packed("Q"), OLD))));
    all.push(("a Continue appeared", Box::new(|base| lay(&at(base, Place::Prev), &packed("P"), OLD)), Box::new(|base| lay(&at(base, Place::Auto), &packed("Q"), OLD))));
    for (what, set, change) in all {
        let route = make(&*set, &new_file());
        let base = route.base.clone();
        let after = Arc::new(Mutex::new(None));
        let (a, b) = (after.clone(), base.clone());
        let change = Box::new(move || {
            change(&b);
            *a.lock().unwrap() = Some(tree(&b));
        });
        let (came, log, _keep) = drive(route, Some(change), |_, _| None);
        let after = after.lock().unwrap().take().unwrap_or_else(|| panic!("{label}, {what}: never got to its source"));
        assert!(!came, "{label}, {what}: it went in");
        assert_eq!(moved(&log, &base), [""; 0], "{label}, {what}");
        assert!(tree(&base) == after, "{label}, {what}: {:#?}", tree(&base).iter().map(|f| f.0.display().to_string()).collect::<Vec<_>>());
    }
}

fn nothing_changes_before_it_may(label: &str, make: Make) {
    let unchanged = |what: &str, route: Route, change: Option<Change>, hook: Box<dyn FnMut(&'static str, &Path) -> Option<i32>>| {
        let base = route.base.clone();
        let before = tree(&base);
        let (came, log, _keep) = drive(route, change, hook);
        assert!(!came, "{label}, {what}: it went in");
        assert_eq!(moved(&log, &base), [""; 0], "{label}, {what}");
        assert!(tree(&base) == before, "{label}, {what}");
    };
    // The source isn't whole.
    let mut wrong = new_file();
    let n = wrong.len() - 1;
    wrong[n] ^= 1;
    unchanged("wrong checksum", make(&two, &wrong), None, Box::new(|_, _| None));
    unchanged("cut off", make(&two, &new_file()[..new_file().len() - 5]), None, Box::new(|_, _| None));
    // The card doesn't answer when what lies there is looked at again.
    for place in [Place::Auto, Place::Prev] {
        let route = make(&two, &new_file());
        let (path, fetched) = (at(&route.base, place), Arc::new(std::sync::atomic::AtomicBool::new(false)));
        let f = fetched.clone();
        let change: Change = Box::new(move || f.store(true, std::sync::atomic::Ordering::SeqCst));
        let hook = move |step: &'static str, p: &Path| (fetched.load(std::sync::atomic::Ordering::SeqCst) && step == "read" && p == path).then_some(libc::EIO);
        unchanged(&format!("{place:?} can't be read again"), route, Some(change), Box::new(hook));
    }
    // A game runs, from the beginning or since.
    let route = make(&two, &new_file());
    let playing = outside::lock(&route.data, &route.base).unwrap();
    if let Some(playing) = playing {
        unchanged("a game runs", route, None, Box::new(|_, _| None));
        drop(playing);
    }
    let route = make(&two, &new_file());
    let (data, base, held) = (route.data.clone(), route.base.clone(), Arc::new(Mutex::new(None)));
    let h = held.clone();
    // One that holds the lock all the while leaves no room for a game to start.
    let change: Change = Box::new(move || *h.lock().unwrap() = Some(outside::lock(&data, &base).unwrap()));
    let before = tree(&route.base);
    let base = route.base.clone();
    let (came, _, _keep) = drive(route, Some(change), |_, _| None);
    let started = held.lock().unwrap().take().expect("it got to its source").is_some();
    assert_eq!(came, !started, "{label}: a game started meanwhile");
    assert!(!started || tree(&base) == before, "{label}: a game started meanwhile");

    // The card is full: what lies there stays under its name, and what is new is empty.
    let route = make(&two, &new_file());
    let base = route.base.clone();
    let dir = base.parent().unwrap().to_path_buf();
    let before = tree(&base);
    let (came, _, _keep) = drive(route, None, move |step, path| (step == "write" && path.starts_with(&dir)).then_some(libc::ENOSPC));
    assert!(!came, "{label}: full card");
    let after = tree(&base);
    assert!(before.iter().all(|f| after.contains(f)), "{label}: full card");
    assert!(after.iter().all(|f| before.contains(f) || f.1.is_empty()), "{label}: full card");
}

/// Another program writes a new Previous quit after everything was compared: it stays, wherever that is.
fn previous_quit_changes_later(label: &str, make: Make) {
    let route = make(&two, &new_file());
    let base = route.base.clone();
    let (_, log, _keep) = drive(route, None, |_, _| None);
    let dir = base.parent().unwrap();
    let first = log.iter().position(|e| e.path.starts_with(dir) && ["make", "make_dir"].contains(&e.step)).unwrap();
    for n in first..log.len() {
        let route = make(&two, &new_file());
        let (base, rotates) = (route.base.clone(), route.rotates);
        let prev = at(&base, Place::Prev);
        let (mut step_no, p) = (0, prev.clone());
        let (_, _, _keep) = drive(route, None, move |_, _| {
            step_no += 1;
            if step_no == n + 1 {
                let beside = p.with_file_name("theirs.tmp");
                fs::write(&beside, packed("Q")).unwrap();
                fs::rename(&beside, &p).unwrap();
            }
            None
        });
        let what = format!("{label}: step {n}, {}", log[n].step);
        assert!(tree(&base).iter().any(|f| f.1 == packed("Q")), "{what}");
        assert!(rotates || holds(&prev, &packed("Q")), "{what}");
    }
}

fn cut_after_every_step(label: &str, make: Make) {
    let route = make(&two, &new_file());
    let (_, log, _keep) = drive(route, None, |_, _| None);
    for n in 0..log.len() {
        let route = make(&two, &new_file());
        let (base, rotates) = (route.base.clone(), route.rotates);
        // Outside of what the unwinding drops.
        let keep = Rc::new(RefCell::new(None));
        let Route { keep: folders, base: b, data, rotates: r, source, run } = route;
        *keep.borrow_mut() = Some(folders);
        let route = Route { keep: Box::new(()), base: b, data, rotates: r, source, run };
        let mut step_no = 0;
        let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            drive(route, None, move |_, _| {
                step_no += 1;
                if step_no == n + 1 {
                    std::panic::resume_unwind(Box::new("the process ends"));
                }
                None
            })
        }));
        let what = format!("{label}: cut at step {n}, {} of {}", log[n].step, log[n].path.display());
        assert!(ended.is_err(), "{what}");
        let all = tree(&base);
        let has = |name: &str| all.iter().any(|f| f.1 == packed(name));
        assert!(has("A"), "{what}");
        assert!(has("P") || rotates && holds(&at(&base, Place::Prev), &packed("A")) && holds(&at(&base, Place::Auto), &new_file()), "{what}");
        // The next start finds one of the two.
        let between = !rotates && !at(&base, Place::Auto).exists() && kept_at(&base).contains(&packed("A"));
        let mut s = open(&base, &keep_dir(&base), Rotates::Yes).begin(PREV_WAIT);
        s.arrive();
        let boot = Steered::new(s.epochs(), At::Ready);
        let on = next_start(&mut s, &boot);
        assert!(on == Some(raw("A")) || on == Some(raw("C")) || on.is_none() && between, "{what}");
    }
}

/// A folder of the player's own for a start in a test.
fn keep_dir(base: &Path) -> PathBuf {
    base.with_file_name("data-of-the-test")
}
