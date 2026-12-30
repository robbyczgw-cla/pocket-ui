//! Whose a file is: what lies somewhere else under a moment's name, which name protects a moment, and which picture is its.

use super::*;

/// Files with the names of this game's moments, in folders where pocket-ui keeps none, and one of another game in the
/// right folder.
fn elsewhere(round: &str) -> Files {
    let mark = fs::read_dir(held_mark().join(format!("states/{GBA}"))).unwrap().map(|e| fs::read(e.unwrap().path()).unwrap()).find(|b| b.starts_with(b"pocket-ui held")).unwrap();
    let text = |what: &str| format!("{what} of somebody else, {round}").into_bytes();
    [
        (".pui-empty/Zelda.pstate1", text("a slot")),
        (".pui-empty/Zelda.pstate1.png", text("a picture")),
        (".pui-empty/Zelda.pstate.auto.z", moment(round)),
        (".pui-empty/Zelda.pstate.auto.z.png", text("a Continue's picture")),
        (".pui-empty/Zelda.pstate.auto.z.held", mark.clone()),
        (".pui-empty/deeper/Zelda.pstate.undo", text("Before load")),
        (".pui-empty/.cores/armgba/Zelda.pstate2", text("another slot")),
        (".cores/unknown/Zelda.pstate2", text("another core's slot")),
        (".cores/Zelda.pstate2", text("a slot of no core")),
        ("copies/Zelda.pstate.earlier1", text("an earlier state")),
        // Cores that never play this console, with every kind of file one leaves.
        (".cores/swanstation/Zelda.pstate1", text("a PlayStation core's slot")),
        (".cores/swanstation/Zelda.pstate1.png", text("its picture")),
        (".cores/swanstation/Zelda.pstate.auto.z", moment(&format!("a PlayStation core's, {round}"))),
        (".cores/swanstation/Zelda.pstate.auto.z.held", mark.clone()),
        (".cores/dsperate/Zelda.pstate.undo", text("a DS core's Before load")),
        (".cores/nodosumi/Zelda.pstate.earlier1", text("a Dreamcast core's earlier state")),
        ("Tetris.pstate1", text("another game's slot")),
        ("Tetris.pstate.auto.z", moment(&format!("another game's, {round}"))),
        ("Tetris.pstate.auto.z.png", text("another game's picture")),
        ("Tetris.pstate.auto.z.prev", text("no moment at all")),
        ("Tetris.pstate.auto.z.held", mark),
        ("Zelda 2.pstate.auto.z.kept0", moment(&format!("a longer name's, {round}"))),
        ("zelda.pstate1", text("a slot by another spelling")),
    ]
    .into_iter()
    .map(|(n, b)| (format!("states/{GBA}/{n}"), b))
    .collect()
}

/// A folder with a mark in it, as a start leaves one.
fn held_mark() -> TestDir {
    let dir = TestDir::in_memory("mark");
    let base = dir.join(format!("states/{GBA}/Zelda"));
    fs::create_dir_all(base.parent().unwrap()).unwrap();
    fs::write(crate::slots::auto_path(&base), moment("any")).unwrap();
    crate::moments::Family::of(&base).ready_to_continue().unwrap();
    dir
}

#[test]
fn a_moments_name_in_another_folder_is_somebody_elses() {
    let zip = |n: &str| zip(&[(&state(GBA, ".auto.z"), &moment(n))]);
    // Without any save here nobody is asked; with one the player says that the backup's come.
    for asked in [false, true] {
        let phone = Phone::new();
        if asked {
            phone.put(&slot(GBA, 0), &moment("slot"));
            phone.put(&format!("states/{GBA}/.cores/armgba/Zelda.pstate2"), &moment("the core's slot"));
            phone.put(&format!("states/{GBA}/Zelda.patch-0123abcd.pstate2"), &moment("the patch's slot"));
        }
        let mut before: Files = Files::new();
        for round in ["first", "second"] {
            let mut theirs = elsewhere(round);
            if !asked && round == "first" {
                theirs.retain(|n, _| n.contains(".pui-empty"));
            }
            for (name, bytes) in &theirs {
                phone.put(name, bytes);
            }
            let plan = phone.choose(&zip(round), asked || round == "second");
            assert!(matches!(commit_import(&phone.dir, plan), Imported::Done(Some(_))), "asked {asked}, {round}");
            let all = phone.below(IMPORT_KEPT);
            assert!(before.iter().all(|(n, b)| all.get(n) == Some(b)), "what an earlier import kept is as it was");
            let strays: Vec<String> = phone.here().into_keys().filter(|n| ["Tetris", "Zelda 2", "swanstation", "dsperate", "nodosumi"].iter().any(|w| n.contains(w))).collect();
            assert!(strays.is_empty(), "asked {asked}, {round}: went into the game's folder: {strays:?}");
            let new: Files = all.iter().filter(|(n, _)| !before.contains_key(*n)).map(|(n, b)| (n.split_once('/').unwrap().1.to_string(), b.clone())).collect();
            assert_eq!(new, theirs, "asked {asked}, {round}: every file of theirs, in its folder, and nothing of the player's own");
            before = all;
        }
        assert!(kept_here(&phone, GBA, &moment("first")), "the Continue that made way");
    }
}

/// A core's slot under a game of another console, and another game's Continue with its picture: wherever the import ends or
/// the storage refuses a step, both are where they were, in the old folder or in what was kept of it.
#[test]
fn what_is_not_the_games_keeps_its_place_wherever_the_import_is_cut() {
    let theirs: Files = [
        (format!("states/{GBA}/.cores/swanstation/Zelda.pstate1"), b"a PlayStation core's slot".to_vec()),
        (format!("states/{GBA}/Tetris.pstate.auto.z"), b"no format of ours".to_vec()),
        (format!("states/{GBA}/Tetris.pstate.auto.z.png"), b"its picture".to_vec()),
    ]
    .into();
    let zip = zip(&[(&state(GBA, ".auto.z"), &moment("N"))]);
    let make = || {
        let phone = Phone::new();
        phone.put(&state(GBA, ".auto.z"), &moment("A"));
        theirs.iter().for_each(|(n, b)| phone.put(n, b));
        phone
    };
    let phone = make();
    let plan = phone.choose(&zip, true);
    let steps = steps_of(&phone, || assert!(matches!(commit_import(&phone.dir, plan), Imported::Done(Some(_)))));
    assert_eq!(phone.kept("old"), theirs);
    on_threads(steps.len(), |n| {
        for fault in [Fault::End, Fault::Once(libc::EIO)] {
            if fault != Fault::End && !fails(steps[n].step) {
                continue;
            }
            let (phone, what) = (make(), format!("{fault:?} at {n}, {:?}", steps[n]));
            let plan = phone.choose(&zip, true);
            let before = phone.here();
            with(&plugged_in(), n, fault, || commit_import(&phone.dir, plan));
            to_the_end(&phone, &what);
            if phone.here() != before {
                let (kept, left) = (phone.kept("old"), phone.below(IMPORT_OLD));
                assert!(theirs.iter().all(|(n, b)| kept.get(n).or(left.get(n)) == Some(b)), "{what}: {:?}", phone.all().keys());
                assert!(theirs.keys().all(|n| phone.read(n).is_none()) && !phone.here().keys().any(|n| n.contains("Tetris")), "{what}: {:?}", phone.here().keys());
                assert!(kept_here(&phone, GBA, &moment("A")) || has(&kept, &moment("A")), "{what}");
            }
        }
    });
}

/// The game's own files, under the core that plays its console and as a patched edition, also one that only a private name is
/// left of: all of them are known as its.
#[test]
fn every_edition_and_core_of_the_game_is_its_own() {
    let phone = Phone::new();
    let bases = [format!("states/{GBA}/Zelda.patch-0123abcd"), format!("states/{GBA}/.cores/armgba/Zelda"), format!("states/{GBA}/.cores/gba_ds/Zelda.patch-0123abcd")];
    for base in &bases {
        phone.put(&format!("{base}.pstate.auto.z"), &moment(base));
        phone.put(&format!("{base}.pstate2"), b"a slot");
    }
    phone.put(&private(&phone, GBA, Kind::Out), &moment("under a private name"));
    // No other file has the name that the private one is of.
    let zip = zip(&[(&format!("{}.pstate.auto.z", bases[0]), &moment("N"))]);
    assert_eq!(phone.import(&zip), Imported::Done(None), "nothing of it is somebody else's");
    for base in &bases {
        assert_eq!(phone.read(&format!("{base}.pstate.auto.z.kept0")), Some(moment(base)), "{:?}", phone.here().keys());
    }
    assert!(kept_here(&phone, GBA, &moment("under a private name")), "{:?}", phone.here().keys());
}

/// Of a game that isn't in the library nobody knows what its files are called.
#[test]
fn an_unknown_games_files_all_stay() {
    const NOBODY: &str = "00000000000000dd";
    let phone = Phone::new();
    let (slot, auto) = (format!("states/{NOBODY}/Game.pstate1"), format!("states/{NOBODY}/Game.pstate.auto.z"));
    phone.put(&slot, b"a slot, perhaps");
    phone.put(&auto, &moment("O"));
    assert!(matches!(phone.import(&zip(&[(&auto, &moment("N"))])), Imported::Done(Some(_))));
    assert_eq!(phone.kept("old"), Files::from([(slot, b"a slot, perhaps".to_vec()), (auto.clone(), moment("O"))]));
    assert_eq!(phone.here(), Files::from([(auto, moment("N"))]));
}

/// The same bytes lie there as an ordinary Continue and as one that was set aside. The backup has them as Previous quit,
/// which the next quit replaces: enough for the first, never for the second.
#[test]
fn a_kept_moment_keeps_its_own_name_beside_an_equal_one() {
    let a = moment("A");
    let phone = Phone::new();
    phone.put(&state(GBA, ".auto.z"), &a);
    phone.put(&state(GBA, ".auto.z.kept0"), &a);
    let zip = zip(&[(&state(GBA, ".auto.z"), &moment("N")), (&state(GBA, ".auto.z.prev"), &a)]);
    let plan = phone.choose(&zip, true);
    let steps = steps_of(&phone, || assert_eq!(commit_import(&phone.dir, plan), Imported::Done(None)));
    assert!(kept_here(&phone, GBA, &a), "only Previous quit has it now: {:?}", phone.here().keys());
    // The next backup brings another Previous quit, as the next quit would.
    let next = super::zip(&[(&state(GBA, ".auto.z"), &moment("M")), (&state(GBA, ".auto.z.prev"), &moment("P"))]);
    assert_eq!(phone.import(&next), Imported::Done(None));
    assert!(kept_here(&phone, GBA, &a) && kept_here(&phone, GBA, &moment("N")), "{:?}", phone.here().keys());

    // The same wherever the process ends.
    on_threads(steps.len(), |n| {
        let phone = Phone::new();
        phone.put(&state(GBA, ".auto.z"), &a);
        phone.put(&state(GBA, ".auto.z.kept0"), &a);
        let plan = phone.choose(&zip, true);
        let what = format!("ended at {:?}", steps[n]);
        with(&plugged_in(), n, Fault::End, || commit_import(&phone.dir, plan));
        to_the_end(&phone, &what);
        assert!(kept_here(&phone, GBA, &a), "{what}: {:?}", phone.all().keys());
    });
}

/// Another core can't load it, whatever its bytes are.
#[test]
fn a_moment_never_counts_on_another_cores_folder() {
    let a = moment("A");
    let own = format!("states/{GBA}/.cores/armgba/Zelda.pstate");
    let phone = Phone::new();
    phone.put(&state(GBA, ".auto.z"), &a);
    phone.put(&format!("{own}.auto.z"), &a);
    phone.put(&format!("{own}.auto.z.kept0"), &a);
    assert_eq!(phone.import(&zip(&[(&state(GBA, ".auto.z"), &moment("N"))])), Imported::Done(None));
    let here = phone.here();
    for folder in [state(GBA, ""), own] {
        let there = here.iter().any(|(n, b)| n.starts_with(&format!("{folder}.auto.z.kept")) && *b == a);
        assert!(there, "none at {folder}: {:?}", here.keys());
    }
}

/// A list from before, with a name on it that protects less than the moment had: it isn't followed.
#[test]
fn a_list_with_a_lesser_name_is_put_right() {
    let a = moment("A");
    let phone = Phone::new();
    phone.put(&state(GBA, ".auto.z.kept0"), &a);
    let plan = phone.choose(&zip(&[(&state(GBA, ".auto.z"), &moment("N")), (&state(GBA, ".auto.z.prev"), &a)]), true);
    let does = |_: usize, step: &'static str, _: &Path| if step == "is_carry" { Does::Ends } else { Does::Nothing };
    assert!(when(&plugged_in(), does, || commit_import(&phone.dir, plan)).0.is_none());
    let mut journal: serde_json::Value = serde_json::from_slice(&phone.read(IMPORT_JOURNAL).unwrap()).unwrap();
    journal["keep"][0]["to"] = state(GBA, ".auto.z.prev").into();
    phone.put(IMPORT_JOURNAL, journal.to_string().as_bytes());
    to_the_end(&phone, "a lesser name");
    assert!(kept_here(&phone, GBA, &a), "{:?}", phone.all().keys());
}

// ---- Pictures -------------------------------------------------------------------------------------------------------

/// The name of the kept moment that holds `bytes`, and the picture beside it.
fn kept_with_picture(phone: &Phone, bytes: &[u8]) -> Option<(String, Option<Vec<u8>>)> {
    let all = phone.game(GBA);
    let name = all.iter().find(|(n, b)| *b == bytes && n.contains(".kept"))?.0.clone();
    let picture = all.get(&format!("{name}.png")).cloned();
    Some((name, picture))
}

#[test]
fn a_moments_picture_comes_along_wherever_the_import_is_cut() {
    let zip = zip(&[(&state(GBA, ".auto.z"), &moment("N")), (&format!("{}.png", state(GBA, ".auto.z")), b"N's picture")]);
    let make = || {
        let phone = Phone::new();
        for (rest, name) in [(".auto.z", "A"), (".auto.z.kept0", "K")] {
            phone.put(&state(GBA, rest), &moment(name));
            phone.put(&format!("{}.png", state(GBA, rest)), format!("{name}'s picture").as_bytes());
        }
        phone
    };
    let check = |phone: &Phone, what: &str| {
        for name in ["A", "K"] {
            let picture = format!("{name}'s picture").into_bytes();
            // The way out keeps the old folder as a whole, each picture beside its moment.
            let whole = phone.kept("old").iter().any(|(n, b)| *b == moment(name) && phone.kept("old").get(&format!("{n}.png")) == Some(&picture));
            let here = kept_with_picture(phone, &moment(name));
            assert!(whole || here.as_ref().is_some_and(|(_, p)| p.as_ref() == Some(&picture)), "{name}: {here:?}, {what}");
        }
        assert_eq!(phone.read(&format!("{}.png", state(GBA, ".auto.z"))).as_deref(), Some(&b"N's picture"[..]), "{what}");
    };
    let phone = make();
    let plan = phone.choose(&zip, true);
    let steps = steps_of(&phone, || assert_eq!(commit_import(&phone.dir, plan), Imported::Done(None)));
    check(&phone, "undisturbed");
    on_threads(steps.len(), |n| {
        for fault in [Fault::End, Fault::Once(libc::EIO)] {
            if fault != Fault::End && !fails(steps[n].step) {
                continue;
            }
            let (phone, what) = (make(), format!("{fault:?} at {n}, {:?}", steps[n]));
            let plan = phone.choose(&zip, true);
            let before = phone.here();
            with(&plugged_in(), n, fault, || commit_import(&phone.dir, plan));
            to_the_end(&phone, &what);
            if phone.here() != before {
                check(&phone, &what);
            }
        }
    });
}

/// The backup has a picture without a moment under a kept name. No moment of the phone's gets it, and it isn't replaced.
#[test]
fn a_picture_that_lies_there_belongs_to_nobody_new() {
    let phone = Phone::new();
    phone.put(&state(GBA, ".auto.z"), &moment("A"));
    phone.put(&format!("{}.png", state(GBA, ".auto.z")), b"A's picture");
    let orphan = format!("{}.png", state(GBA, ".auto.z.kept0"));
    assert_eq!(phone.import(&zip(&[(&state(GBA, ".auto.z"), &moment("N")), (&orphan, b"another picture")])), Imported::Done(None));
    assert_eq!(phone.read(&orphan).as_deref(), Some(&b"another picture"[..]));
    let (name, picture) = kept_with_picture(&phone, &moment("A")).unwrap();
    assert_eq!(picture.as_deref(), Some(&b"A's picture"[..]), "{name}");
}

/// The backup has the moment already, with a picture of its own. The phone's isn't thrown away for that.
#[test]
fn a_picture_that_isnt_carried_over_is_kept() {
    let phone = Phone::new();
    let kept = state(GBA, ".auto.z.kept0");
    phone.put(&kept, &moment("A"));
    phone.put(&format!("{kept}.png"), b"the phone's picture");
    let done = phone.import(&zip(&[(&kept, &moment("A")), (&format!("{kept}.png"), b"the backup's picture")]));
    assert!(matches!(done, Imported::Done(Some(_))), "{done:?}");
    assert_eq!(phone.read(&format!("{kept}.png")).as_deref(), Some(&b"the backup's picture"[..]));
    assert_eq!(phone.kept("old").get(&format!("{kept}.png")).map(Vec::as_slice), Some(&b"the phone's picture"[..]));
}

// ---- What is in the way ---------------------------------------------------------------------------------------------

/// Half a slot of an earlier try lies in the folder that the backup was unpacked to.
#[test]
fn only_what_was_picked_goes_in() {
    let zip = zip(&[(&state(GBA, ".auto.z"), &moment("N"))]);
    let left: [(&str, fn(&Phone)); 4] = [
        ("half a slot", |p| p.put(&format!("{IMPORT_PART}/{}", slot(GBA, 1)), b"half")),
        ("another game", |p| p.put(&format!("{IMPORT_PART}/{}", slot(GB, 1)), b"half")),
        ("a link", |p| std::os::unix::fs::symlink("nowhere", p.dir.join(IMPORT_PART).join(slot(GBA, 1))).unwrap()),
        ("a file missing", |p| fs::remove_file(p.dir.join(IMPORT_PART).join(state(GBA, ".auto.z"))).unwrap()),
    ];
    for (what, leave) in left {
        let phone = Phone::new();
        phone.put(&slot(GBA, 0), &moment("slot"));
        let plan = phone.choose(&zip, true);
        leave(&phone);
        let before = phone.here();
        assert!(matches!(commit_import(&phone.dir, plan), Imported::Refused(_)), "{what}");
        assert!(phone.here() == before && phone.journal().is_none() && phone.starts(GBA), "{what}");
        // What was unpacked is only a copy: it goes, and the same backup comes in.
        assert_eq!(recover_import(&phone.dir), None, "{what}");
        assert_eq!(phone.import(&zip), Imported::Done(None), "{what}");
    }
}

/// A file has the name of the folder that everything unknown goes to. No import counts names for ever over that.
#[test]
fn a_file_in_the_kept_folders_place_ends_in_an_answer() {
    let phone = Phone::new();
    phone.put(&slot(GBA, 0), &moment("slot"));
    phone.put(IMPORT_KEPT, b"a file");
    let plan = phone.choose(&zip(&[(&state(GBA, ".auto.z"), &moment("N"))]), true);
    let before = phone.here();
    let (phone, done) = in_time(move || {
        let done = commit_import(&phone.dir, plan);
        (phone, done)
    });
    assert!(matches!(done, Imported::Refused(_)), "{done:?}");
    assert!(phone.here() == before && phone.starts(GBA) && phone.journal().is_none());

    // It came there while an import was under way: the journal says the same import as before, and once the file is gone it
    // goes on.
    let phone = Phone::new();
    phone.put(&slot(GBA, 0), &moment("slot"));
    phone.put(&format!("states/{GBA}/unknown"), b"somebody's");
    let plan = phone.choose(&zip(&[(&state(GBA, ".auto.z"), &moment("N"))]), true);
    let does = |_: usize, step: &'static str, _: &Path| if step == "is_carried" { Does::Ends } else { Does::Nothing };
    assert!(when(&plugged_in(), does, || commit_import(&phone.dir, plan)).0.is_none());
    let id = phone.journal().unwrap().id;
    phone.put(IMPORT_KEPT, b"a file");
    let phone = in_time(move || {
        recover_import(&phone.dir);
        phone
    });
    assert!(phone.starts(GBA), "nothing protected waits for it any more");
    assert_eq!(phone.below(IMPORT_OLD).get(&format!("states/{GBA}/unknown")).map(Vec::as_slice), Some(&b"somebody's"[..]));
    assert_eq!(phone.journal().map(|j| j.id).unwrap_or(id), id, "the number is the one it began with");
    assert_eq!(phone.read(IMPORT_KEPT).as_deref(), Some(&b"a file"[..]));
}
