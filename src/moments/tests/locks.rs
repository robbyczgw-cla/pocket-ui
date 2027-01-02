//! Who may write a game's files when: the name of its lock, the writers that have to wait for it ([`waits`]), and what a move
//! to another name takes along.

use super::from_outside::holds;
use super::*;
use crate::moments::outside::{self, Exclusion, IfTaken, Installed, MovedTo, Way};

/// Everything below these folders: name, content and time.
pub(crate) fn all(folders: &[&Path]) -> Vec<(PathBuf, Vec<u8>, SystemTime)> {
    let mut todo: Vec<PathBuf> = folders.iter().map(|f| f.to_path_buf()).collect();
    let mut out = Vec::new();
    while let Some(dir) = todo.pop() {
        for e in fs::read_dir(dir).into_iter().flatten().flatten() {
            match e.file_type().unwrap().is_dir() {
                true => todo.push(e.path()),
                false => out.push((e.path(), fs::read(e.path()).unwrap(), e.metadata().unwrap().modified().unwrap())),
            }
        }
    }
    out.sort();
    out
}

/// A writer below `folders` whose game's lock is that of `base`: while somebody has it nothing changes there and `run` says
/// so; afterwards the same call goes through.
pub(crate) fn waits(label: &str, data: &Path, base: &Path, folders: &[&Path], run: &mut dyn FnMut() -> bool) {
    let before = all(folders);
    let playing = outside::lock(data, base).unwrap().expect("nobody has it");
    assert!(!run(), "{label}: went on while the game's lock is held");
    assert!(all(folders) == before, "{label}: changed a file while the game's lock is held");
    drop(playing);
    assert!(run(), "{label}: doesn't go on when the lock is free");
    assert!(all(folders) != before, "{label}: did nothing");
}

/// One game, one lock: whichever core and patch it is played with, however its name is spelled, and also for the file it saves
/// itself.
#[test]
fn every_way_to_a_game_has_its_one_lock() {
    let d = TestDir::new("moments-one-lock");
    let (roms, states) = (d.join("roms"), d.join("roms/savestates"));
    fs::create_dir_all(states.join("gba/.cores/armgba")).unwrap();
    let key = outside::lock_key(&states.join("gba/Game"));
    for same in ["gba/.cores/armgba/Game", "gba/.cores/dsperate/Game", "gba/GAME", "GBA/game", "gba/Game.patch-0123abcd", "gba/.cores/armgba/Game.patch-0123ABCD"] {
        assert_eq!(outside::lock_key(&states.join(same)), key, "{same}");
    }
    for other in ["gb/Game", "gba/Game 2", "gba/Game.patch-0123abc", "gba/.patch-0123abcd", "gba/sub/Game"] {
        assert_ne!(outside::lock_key(&states.join(other)), key, "{other}");
    }
    let of_save = |rel: &str| outside::base_of_save(&states, &roms, &roms.join(rel)).map(|b| outside::lock_key(&b));
    for save in ["gba/Game.srm", "gba/Sub/Game.sav", "gba/GAME.SRM", "gba/Game.rtc", "gba/Game.patch-0123abcd.srm"] {
        assert_eq!(of_save(save).as_ref(), Some(&key), "{save}");
    }
    assert_eq!(of_save("Game.srm"), None, "no console's folder");
    let psx = outside::lock_key(&states.join("psx/Game"));
    for card in ["psx/Game_1.mcd", "psx/Game_2.MCR", "psx/Game.srm"] {
        assert_eq!(of_save(card).as_ref(), Some(&psx), "{card}");
    }
    assert_ne!(of_save("psx/Game_1.srm").as_ref(), Some(&psx), "a game of that name");
    // The Android player's folders say whose they are by themselves.
    let phone = d.join("phone");
    for rel in ["states/00000000000000aa/Game", "states/00000000000000aa/.cores/armgba/Game", "saves/00000000000000aa/Game"] {
        assert_eq!(outside::lock_key(&phone.join(rel)), "00000000000000aa", "{rel}");
    }
}

/// The spellings a card that ignores case takes for a guarded or a private name.
#[test]
fn another_spelling_is_the_same_name() {
    for (typed, ours) in [
        ("roms/savestates/gba/Game.PSTATE.AUTO.Z", "roms/savestates/gba/Game.pstate.auto.z"),
        ("roms/savestates/GBA/GAME.Pstate.Auto.z.PREV", "roms/savestates/GBA/GAME.pstate.auto.z.prev"),
        ("a/Game.PSTATE1.PNG", "a/Game.pstate1.png"),
        ("a.PSTATE.b/Game.SRM", "a.PSTATE.b/Game.SRM"),
        ("a/.PSTATE.AUTO", "a/.PSTATE.AUTO"),
    ] {
        assert_eq!(outside::own_spelling(typed), ours);
    }
    for private in [".pui-x/a.srm", "a/.PUI-0123456789abcdef-1.new", "a/Game.pstate.auto.z.held", "a/Game.PSTATE.AUTO.Z.HELD", "states/.Pui-Empty/Game.srm"] {
        assert!(outside::is_private(Path::new(private)), "{private}");
    }
    for open in ["a/Game.pstate.auto.z", "a/pui-x.srm", "a/Game.held"] {
        assert!(!outside::is_private(Path::new(open)), "{open}");
    }
}

fn move_to(card: &Card, to: &Family) -> Result<MovedTo, Blocked> {
    let locks = outside::lock_all(&card.dir.join("data"), &[&card.base(), &to.base]).unwrap().unwrap();
    let of = |base: &Path| locks.iter().map(Exclusion::of).find(|x| x.covers(base)).unwrap();
    card.family().move_to(to, IfTaken::Leave, &of(&card.base()), &of(&to.base))
}

fn pictured() -> (Card, Family) {
    let card = Card::with_two();
    card.put_bytes(&slots::preview_path(&card.auto()), b"picture of A");
    slots::battery_unsaved(&card.auto(), true);
    let to = Family::of(&card.dir.join("states/Other"));
    (card, to)
}

/// A picture lies under a kept name without its moment. The Continue that makes way takes the next one: it neither gets the
/// other picture nor replaces it.
#[test]
fn a_kept_moment_gets_nobody_elses_picture() {
    let (card, _) = pictured();
    let orphan = slots::preview_path(&with(&card.auto(), ".kept0"));
    card.put_bytes(&orphan, b"somebody's");
    assert!(matches!(card.bring(card.decide().unwrap(), "C", Way::Replaces), Installed::Done));
    let kept = with(&card.auto(), ".kept1");
    assert!(holds(&kept, &packed("A")) && holds(&slots::preview_path(&kept), b"picture of A"), "{:?}", card.files());
    assert!(holds(&orphan, b"somebody's"), "the other picture is replaced");
}

/// A picture and a note that lie at the new name without their moment, newer than what comes: they say nothing about it. They
/// go to a name of their own, and what belongs to the Continue arrives with it.
#[test]
fn a_picture_without_its_moment_makes_way() {
    let (card, to) = pictured();
    card.put_bytes(&slots::preview_path(&to.auto()), b"somebody's");
    assert!(matches!(move_to(&card, &to), Ok(MovedTo::Done(_))));
    assert!(holds(&to.auto(), &packed("A")) && holds(&slots::preview_path(&to.auto()), b"picture of A"), "{:?}", card.files());
    assert!(card.files().iter().any(|(name, bytes)| bytes == b"somebody's" && !name.starts_with("Other.pstate.auto.z.png")), "the other picture is gone");
    assert!(with(&to.auto(), ".battery-unsaved").exists());
}

/// A picture that can't be moved: the move says so, and the next one goes on with exactly what is left.
#[test]
fn a_picture_that_cannot_move_is_not_forgotten() {
    let (card, to) = pictured();
    let picture = slots::preview_path(&to.auto());
    let (refused, _) = record(move |step, path| (step == "rename" && path == picture).then_some(libc::EIO), || move_to(&card, &to));
    assert!(refused.is_err(), "a picture stayed behind and nobody said so: {refused:?}");
    assert!(holds(&slots::preview_path(&card.auto()), b"picture of A"), "{:?}", card.files());
    assert!(matches!(move_to(&card, &to), Ok(MovedTo::Done(_))));
    assert!(holds(&to.auto(), &packed("A")) && holds(&slots::preview_path(&to.auto()), b"picture of A"), "{:?}", card.files());
}

/// Two games that each lie under a mark aren't one move somebody began: nothing of the one goes to the other.
#[test]
fn two_marks_are_no_move_under_way() {
    let (card, to) = pictured();
    card.put_bytes(&card.family().held(), MARK);
    card.put_bytes(&to.name(true, Place::Auto), &packed("theirs"));
    card.put_bytes(&to.held(), MARK);
    let before = card.files();
    assert!(matches!(move_to(&card, &to), Ok(MovedTo::Taken)));
    assert!(card.files() == before, "{:?}", card.files());
}

/// Whether something lies beside the Continue can't be said: then it isn't an ordinary one.
#[test]
fn what_cannot_be_looked_at_is_not_settled() {
    let card = Card::with_two();
    assert!(!card.family().unsettled());
    let retry = card.path(Place::Retry);
    let (unsettled, _) = record(move |step, path| (step == "look" && path == retry).then_some(libc::EIO), || card.family().unsettled());
    assert!(unsettled, "an error counts as nothing there");
}

/// "From the start" beside a Continue and one that a start took: the mark comes before anything moves, and when it can't be
/// made every file keeps its name and its bytes.
#[test]
fn nothing_moves_for_a_save_without_the_mark() {
    for (rotates, free) in PLAYERS.into_iter().flat_map(|r| [(r, true), (r, false)]) {
        let card = Card::new();
        card.put(Place::Taken, "T");
        card.put(Place::Auto, "B");
        let mut s = card.open(rotates);
        s.leave();
        let boot = Steered::new(s.epochs(), At::Ready);
        let held = card.family().held();
        if !free {
            fs::write(&held, THEIRS).unwrap();
        }
        let before = card.files();
        let early = Rc::new(std::cell::Cell::new(false));
        let (e, h) = (early.clone(), held.clone());
        let (done, _) = record(
            move |step, path| {
                e.set(e.get() | (step == "rename" && path.to_string_lossy().contains(".kept") && !holds(&h, MARK)));
                None
            },
            || save(&mut s, &boot, "N"),
        );
        assert!(!early.get(), "{rotates:?}: a moment moved before the Continue beside it had its mark");
        if free {
            assert!(matches!(done, Published::Done), "{done:?}");
            // B is the one that this save replaces.
            assert!(card.has("T") && card.holds(&card.auto(), "N"), "{:?}", card.files());
        } else {
            assert!(!matches!(done, Published::Done), "{done:?}");
            let after = card.files();
            assert!(before.iter().all(|f| after.contains(f)), "{rotates:?}: a moment moved without the mark");
        }
    }
}

/// The launcher's question before a start leaves its mark only when nobody is at the game.
#[test]
fn the_question_before_a_start_waits_too() {
    let card = Card::with_two();
    let (data, base) = (card.dir.join("data"), card.base());
    let held = card.family().held();
    waits("before a start", &data, &base, &[&card.dir.join("states")], &mut || {
        assert!(outside::ready_to_continue(&data, &base).is_ok());
        held.exists()
    });
    // Something else has the mark's name: that is what the player is asked about.
    fs::write(&held, THEIRS).unwrap();
    assert!(outside::ready_to_continue(&data, &base).is_err());
}

/// The folders an import takes for a core's own are the ones the player makes, no more and no fewer.
#[test]
fn the_cores_folders_are_the_players() {
    use crate::moments::carry::{cores, Whose};
    let own = ["armgba", "dsperate", "gba_ds", "nodosumi", "swanstation"];
    let others = ["mgba", "gpsp", "melondsds", "flycast", "pcsx_rearmed", "snes9x", "gambatte", "ppsspp", "fceumm"];
    for system in ["gba", "gbah", "gbav", "gb", "gbc", "gbh", "gbch", "nds", "psx", "dreamcast", "snes", "nes", "psp", ""] {
        let whose = Whose { system: system.into(), stem: "Game".into() };
        let shared = slots::base_for_core(system, "Game", "none");
        for core in own.iter().chain(&others) {
            let base = slots::base_for_core(system, "Game", core);
            let below = base.parent().unwrap().strip_prefix(shared.parent().unwrap()).unwrap().to_path_buf();
            // GBA DS plays the Game Boy Advance only (`armgba::bases`), whatever a base would be called.
            let plays = *core != "gba_ds" || crate::armgba::bases(system, &shared).contains(&base);
            assert_eq!(whose.has_place(&below), plays, "{system} {core}: {}", below.display());
            assert_eq!(cores(system).contains(core), plays && !below.as_os_str().is_empty(), "{system} {core}");
        }
        for nobodys in [".cores", ".cores/mgba", ".cores/armgba/deeper", "copies", ".CORES/armgba"] {
            assert!(!whose.has_place(Path::new(nobodys)), "{system}: {nobodys}");
        }
    }
}
