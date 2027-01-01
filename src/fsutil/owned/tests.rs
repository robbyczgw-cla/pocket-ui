//! The steps a moment is put away with, each with another program stepping in or the card saying no at that very point
//! (`steps`). What the player would notice in every one of them: a moment that is gone.

use super::steps::{record, Entry};
use super::*;
use crate::state_file::StateError;
use crate::testutil::TestDir;
use std::time::{Duration, SystemTime};

const AUTO: &str = "Game.pstate.auto.z";

/// A moment as the card holds it, longer than two parts. Another `seed` gives another one of the same length.
fn moment(seed: u32) -> Vec<u8> {
    let mut x = seed.wrapping_mul(2_654_435_761) | 1;
    // Noise doesn't pack, so every seed gives the same length: only then can a change keep it.
    let raw: Vec<u8> = (0..600_000)
        .map(|_| {
            x ^= x << 13;
            x ^= x >> 17;
            x ^= x << 5;
            (x >> 11) as u8
        })
        .collect();
    let packed = crate::state_file::pack(&raw).unwrap();
    assert!(packed.len() > 2 * PART);
    packed
}

/// `path` with `bytes`, on a day long past: a change made now always shows in its time.
fn put(path: &Path, bytes: &[u8]) {
    fs::write(path, bytes).unwrap();
    set_time(path, SystemTime::UNIX_EPOCH + Duration::from_secs(1_600_000_000));
}

fn set_time(path: &Path, at: SystemTime) {
    File::options().write(true).open(path).unwrap().set_modified(at).unwrap();
}

/// Another program writes into the file that is there, as it is: same file, and with `keep_time` the same time.
fn change(path: &Path, at: u64, bytes: &[u8], keep_time: bool) {
    let time = fs::metadata(path).unwrap().modified().unwrap();
    let f = File::options().write(true).open(path).unwrap();
    f.write_all_at(bytes, at).unwrap();
    if keep_time {
        f.set_modified(time).unwrap();
    }
}

fn add(path: &Path, bytes: &[u8]) {
    File::options().append(true).open(path).unwrap().write_all(bytes).unwrap();
}

/// Everything in a folder and below: name and content.
fn tree(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut out = Vec::new();
    for e in fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        let name = p.file_name().unwrap().to_string_lossy().into_owned();
        if fs::symlink_metadata(&p).unwrap().is_dir() {
            out.extend(tree(&p).into_iter().map(|(n, b)| (format!("{name}/{n}"), b)));
        } else {
            out.push((name, fs::read(&p).unwrap()));
        }
    }
    out.sort();
    out
}

fn is_there(dir: &Path, bytes: &[u8]) -> bool {
    tree(dir).iter().any(|(_, b)| b == bytes)
}

fn settled(own: &Own, bytes: &[u8]) -> Settled {
    match confirm(own, &Content::of(bytes)) {
        Confirmed::Settled(s) => s,
        other => panic!("not settled: {other:?}"),
    }
}

/// `steps` occur in the log in this order, each with a path that ends as given.
fn in_order(log: &[Entry], steps: &[(&str, &Path)]) {
    let mut rest = log.iter();
    for (step, path) in steps {
        assert!(rest.any(|e| e.step == *step && e.path == *path && e.errno == 0), "no `{step}` of {} at its place in {log:#?}", path.display());
    }
}

/// The whole way of a new moment: private file, name, proof.
fn put_new(dir: &Path, name: &str, bytes: &[u8]) -> io::Result<Own> {
    let mut made = make(dir, name.as_ref(), Kind::New)?;
    made.append(bytes)?;
    made.finish(bytes)?;
    let (own, want) = made.publish(&dir.join(name)).map_err(|(_, e)| io::Error::other(format!("{e:?}")))?;
    match confirm(&own, &want) {
        Confirmed::Settled(_) => Ok(own),
        other => Err(io::Error::other(format!("{other:?}"))),
    }
}

/// Another program writes into our new file while we do: between two parts, after our look at the length and before the
/// write, before the first part, after the last. What it wrote is there in full afterwards, whether shorter than the rest
/// we had to write, as long or longer; nothing gets a name, and clearing the attempt away leaves the file alone.
#[test]
fn a_found_file_is_never_written_between_two_of_our_writes() {
    let ours = moment(1);
    let rest = ours.len() - PART;
    assert_eq!(ours.len().div_ceil(PART), 3);
    // The point, and how many of our parts are in the file when the writing stops.
    for (at, nth, parts) in [
        ("before_first_part", 1, 0),
        ("before_write", 1, 1),
        ("between_parts", 1, 1),
        ("before_write", 2, 2),
        ("between_parts", 2, 2),
        ("before_write", 3, 3),
        ("after_last_part", 1, 3),
    ] {
        for len in [1, 5_000, rest, rest + 70_000] {
            let what = format!("{at} {nth}, {len} bytes");
            let d = TestDir::new("owned-append");
            let theirs: Vec<u8> = (0..len).map(|i| b"THEIRS"[i % 6]).collect();
            let (f, mut seen) = (theirs.clone(), 0);
            let hook = move |step: &'static str, path: &Path| {
                if step == at {
                    seen += 1;
                    if seen == nth {
                        add(path, &f);
                    }
                }
                None
            };
            let ((done, retired), log) = record(hook, || {
                let mut made = make(&d, AUTO.as_ref(), Kind::New).unwrap();
                let done = made.append(&ours).and_then(|()| made.finish(&ours));
                assert!(made.append(b"more").is_err(), "{what}: the writing stops for good");
                (done, discard(made, &ours))
            });
            assert_eq!(done.unwrap_err().kind(), io::ErrorKind::InvalidData, "{what}");
            assert!(matches!(retired, Retired::Kept(_, Kept::Shared)), "{what}: {retired:?}");
            let left = tree(&d);
            assert_eq!(left.len(), 1, "{what}: {:?}", left.iter().map(|l| &l.0).collect::<Vec<_>>());
            assert!(left[0].0.ends_with(".new"), "{what}: {}", left[0].0);
            assert!(left[0].1.windows(len).any(|w| w == theirs), "{what}: what the other program wrote is still whole");
            assert!(log.iter().all(|e| e.step != "empty" && e.step != "rename"), "{what}");
            assert_eq!(log.iter().filter(|e| e.step == "write").count(), parts, "{what}: nothing is written once it shows");
        }
    }
}

/// What the other program adds is exactly what would have come next: one byte of it, all that was still missing, or our
/// first bytes before we wrote any. By its content the file would pass for a beginning of ours; by what was written it
/// doesn't, so nothing of it goes. An attempt with nothing but our own part is still cleared away.
#[test]
fn what_another_program_added_is_kept_also_when_it_fits_ours() {
    let ours = moment(1);
    let fit = |at: &'static str, theirs: Vec<u8>, whole: Vec<u8>| {
        let what = format!("{at}, {} bytes", theirs.len());
        let d = TestDir::new("owned-append-fits");
        let mut once = Some(theirs);
        let (retired, log) = record(
            move |step, path| {
                if step == at {
                    if let Some(f) = once.take() {
                        add(path, &f);
                    }
                }
                None
            },
            || {
                let mut made = make(&d, AUTO.as_ref(), Kind::New).unwrap();
                let done = made.append(&ours).map_err(|e| e.kind());
                assert_eq!(done, Err(io::ErrorKind::InvalidData), "{what}: went on writing into another program's bytes");
                let name = made.path().file_name().unwrap().to_string_lossy().into_owned();
                (name, discard(made, &ours))
            },
        );
        let (name, retired) = retired;
        assert_eq!(tree(&d), [(name, whole)], "{what}: what another program wrote is gone");
        assert!(matches!(retired, Retired::Kept(_, Kept::Shared)), "{what}: {retired:?}");
        assert!(log.iter().all(|e| e.step != "empty" && e.step != "rename"), "{what}");
    };
    fit("between_parts", ours[PART..PART + 1].to_vec(), ours[..PART + 1].to_vec());
    fit("between_parts", ours[PART..].to_vec(), ours.clone());
    fit("before_first_part", ours[..1].to_vec(), ours[..1].to_vec());
    fit("before_first_part", ours.clone(), ours.clone());
    // Seen first when it is cleared away.
    let d = TestDir::new("owned-append-fits-late");
    let mut made = make(&d, AUTO.as_ref(), Kind::New).unwrap();
    made.append(&ours[..PART]).unwrap();
    add(made.path(), &ours[PART..PART + 1]);
    assert!(matches!(discard(made, &ours), Retired::Kept(_, Kept::Shared)));
    assert!(is_there(&d, &ours[..PART + 1]));
    // Seen while writing, and cut off again before the file is cleared away: it was shared all the same.
    let mut made = make(&d, AUTO.as_ref(), Kind::New).unwrap();
    made.append(&ours[..PART]).unwrap();
    add(made.path(), &ours[PART..PART + 1]);
    assert!(made.append(&ours[PART..]).is_err());
    File::options().write(true).open(made.path()).unwrap().set_len(PART as u64).unwrap();
    assert!(matches!(discard(made, &ours), Retired::Kept(_, Kept::Shared)));
    // Nothing but ours.
    for parts in [0, PART, ours.len()] {
        let d = TestDir::new("owned-append-own");
        let mut made = make(&d, AUTO.as_ref(), Kind::New).unwrap();
        made.append(&ours[..parts]).unwrap();
        assert!(matches!(discard(made, &ours), Retired::Emptied(None)), "{parts}");
        assert!(tree(&d).iter().all(|(_, b)| b.is_empty()), "{parts}");
    }
}

/// A file is finished once, and what is known of it then stays true: a second try changes nothing, and one that failed
/// can't be given a name. The time an older moment was taken goes with a copy of it, and only before that.
#[test]
fn a_file_is_finished_once() {
    let d = TestDir::new("owned-finish-once");
    let ours = moment(1);
    let taken = SystemTime::UNIX_EPOCH + Duration::from_secs(1_500_000_000);
    let mut made = make(&d, AUTO.as_ref(), Kind::New).unwrap();
    made.append(&ours).unwrap();
    made.set_modified(taken).unwrap();
    made.finish(&ours).unwrap();
    assert!(made.finish(&ours).is_err(), "finished a second time");
    assert!(made.finish(b"something else").is_err(), "finished a second time with something else");
    assert!(made.set_modified(SystemTime::now()).is_err());
    let (own, want) = made.publish(&d.join(AUTO)).map_err(|e| e.1).unwrap();
    assert_eq!(want, Content::of(&ours));
    assert!(matches!(confirm(&own, &want), Confirmed::Settled(_)));
    assert_eq!(own.modified().unwrap(), taken);
    // Not what it says it is: no name, not even after a second try with the right bytes.
    let mut made = make(&d, AUTO.as_ref(), Kind::New).unwrap();
    made.append(&ours).unwrap();
    assert!(made.finish(b"something else").is_err());
    assert!(made.finish(&ours).is_err());
    assert!(matches!(made.publish(&d.join("other")), Err((_, Moved::Not(_)))));
    assert!(!d.join("other").exists());
}

/// Another program gives our file a second name, the very one it is to get. The name is taken then, by whatever it is:
/// nothing was moved, and nothing says so.
#[test]
fn a_second_name_of_ours_is_no_arrival() {
    let ours = moment(1);
    let d = TestDir::new("owned-link-publish");
    let mut made = make(&d, AUTO.as_ref(), Kind::New).unwrap();
    made.append(&ours).unwrap();
    made.finish(&ours).unwrap();
    let private = made.path().to_path_buf();
    fs::hard_link(&private, d.join(AUTO)).unwrap();
    let done = made.publish(&d.join(AUTO));
    let Err((made, Moved::Not(e))) = done else { panic!("published a file that still has its private name: {done:?}") };
    assert_eq!((e.kind(), made.path()), (io::ErrorKind::AlreadyExists, &*private));
    assert_eq!([fs::read(&private).unwrap(), fs::read(d.join(AUTO)).unwrap()], [ours.clone(), ours.clone()]);

    for errno in [None, Some(libc::EIO)] {
        let d = TestDir::new("owned-link-move");
        let (from, to) = (d.join("from"), d.join("to"));
        put(&from, &ours);
        let mut moved = own(&from).unwrap();
        fs::hard_link(&from, &to).unwrap();
        // The card's answer may also leave it open: with both names there, it wasn't moved.
        let (done, _) = record(move |step, _| errno.filter(|_| step == "rename"), || move_own(&mut moved, &to));
        assert!(matches!(done, Err(Moved::Not(_))), "{errno:?}: a file under both names counts as moved: {done:?}");
        assert_eq!(moved.path(), from);
        assert_eq!([fs::read(&from).unwrap(), fs::read(&to).unwrap()], [ours.clone(), ours.clone()]);
    }
}

/// A file that grows after its length was looked at is not read past the limit: the player could run out of memory.
#[test]
fn the_limit_holds_while_a_file_grows() {
    for at in ["before_measure", "before_read", "read"] {
        for more in [1, 3 * PART] {
            let d = TestDir::new("owned-limit");
            let path = d.join("found");
            put(&path, &[7; 1000]);
            let found = own(&path).unwrap();
            let mut once = true;
            let hook = move |step: &'static str, p: &Path| {
                if step == at && std::mem::take(&mut once) {
                    add(p, &vec![8; more]);
                }
                None
            };
            let mut got = 0;
            let (done, _) = record(hook, || match at {
                "before_measure" => found.read(1000).map(|(b, _)| b.len()),
                _ => found.steady(1000, |part| got += part.len()).map(|_| 0),
            });
            assert_eq!(done.map_err(|e| e.kind()), Err(io::ErrorKind::InvalidData), "{at}, {more}: read past the limit");
            assert!(got <= 1000, "{at}, {more}: {got} bytes handed on");
            // As long as it is allowed to be, and no longer.
            assert_eq!(found.read(1000 + more as u64).unwrap().0.len(), 1000 + more);
            assert!(found.read(999 + more as u64).is_err());
        }
    }
}

/// The card gives back other bytes than it was given: the new moment gets no name. After the read-back only the proof can
/// notice a change, and does.
#[test]
fn a_found_file_is_never_taken_for_ours_after_the_read_back() {
    let d = TestDir::new("owned-append-late");
    let ours = moment(1);
    let spoil = |step: &'static str, path: &Path| {
        if step == "forget_pages" {
            change(path, 300_000, b"other bytes", true);
        }
        None
    };
    let (made, _) = record(spoil, || {
        let mut made = make(&d, AUTO.as_ref(), Kind::New).unwrap();
        made.append(&ours).unwrap();
        assert_eq!(made.finish(&ours).unwrap_err().kind(), io::ErrorKind::InvalidData);
        made
    });
    let Err((made, Moved::Not(_))) = made.publish(&d.join(AUTO)) else { panic!("it got the name") };
    fs::remove_file(made.path()).unwrap();
    let mut made = make(&d, AUTO.as_ref(), Kind::New).unwrap();
    made.append(&ours).unwrap();
    made.finish(&ours).unwrap();
    add(made.path(), b"THEIRS");
    let (own, want) = made.publish(&d.join(AUTO)).map_err(|e| e.1).unwrap();
    assert!(matches!(confirm(&own, &want), Confirmed::Changed));
    assert_eq!(tree(&d), [(AUTO.to_string(), [ours.as_slice(), b"THEIRS"].concat())]);
}

/// Files that lie there already, under our private names too, keep name, place and bytes through everything the steps do:
/// empty ones, and ones that begin like a moment of ours and end too soon. A pair of probe files that isn't ours as well.
#[test]
fn a_found_file_is_never_written() {
    let d = TestDir::new("owned-found");
    let (old, new) = (moment(1), moment(2));
    fs::create_dir(d.join(EMPTIED)).unwrap();
    let family = family_of(AUTO.as_ref());
    let mut found = Vec::new();
    for (i, dir) in [d.to_path_buf(), d.join(EMPTIED)].iter().enumerate() {
        for (j, kind) in Kind::ALL.iter().enumerate() {
            for (k, bytes) in [&b""[..], &new[..5_000], &[&new[..new.len() - 1], b"x"].concat()].into_iter().enumerate() {
                found.push((dir.join(format!(".pui-{family}-{:032x}{}", i * 100 + j * 10 + k, kind.suffix())), bytes.to_vec()));
            }
        }
    }
    found.push((d.join(format!(".pui-probe-{:032x}-a", 7)), b"not a probe".to_vec()));
    found.push((d.join(format!(".pui-probe-{:032x}-b", 7)), b"".to_vec()));
    for (p, bytes) in &found {
        put(p, bytes);
    }
    let inodes: Vec<u64> = found.iter().map(|(p, _)| fs::metadata(p).unwrap().ino()).collect();

    let ((), log) = record(|_, _| None, || {
        assert_eq!(probe(&d), Volume::Swap);
        for round in 0..2 {
            let (was, is) = if round == 0 { (&old, &new) } else { (&new, &old) };
            if round == 0 {
                put(&d.join(AUTO), was);
            }
            let mut before = own(&d.join(AUTO)).unwrap();
            move_own(&mut before, &d.join("Game.pstate.auto.z.taken")).unwrap();
            let now = put_new(&d, AUTO, is).unwrap();
            assert!(matches!(retire(before, &Known::of(was).unwrap(), settled(&now, is)), Retired::Emptied(None)));
            let mut gave_up = make(&d, AUTO.as_ref(), Kind::New).unwrap();
            gave_up.append(&is[..PART]).unwrap();
            assert!(matches!(discard(gave_up, is), Retired::Emptied(None)));
        }
    });
    for ((p, bytes), ino) in found.iter().zip(inodes) {
        assert_eq!((&fs::read(p).unwrap(), fs::metadata(p).unwrap().ino()), (bytes, ino), "{}", p.display());
    }
    assert_eq!(fs::read(d.join(AUTO)).unwrap(), old);
    // Written only where this process made the file, emptied only there or what was put aside.
    let made: Vec<&PathBuf> = log.iter().filter(|e| e.step == "make").map(|e| &e.path).collect();
    for e in log.iter().filter(|e| e.step == "write") {
        assert!(made.contains(&&e.path), "written without being made here: {}", e.path.display());
    }
    assert!(log.iter().filter(|e| ["write", "empty", "make", "open_to_empty"].contains(&e.step)).all(|e| found.iter().all(|(p, _)| *p != e.path)));
    // A name that is taken is no new file, whatever lies there.
    let taken = &found[0].0;
    assert_eq!(make_at(taken.clone()).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    let link = d.join("link");
    std::os::unix::fs::symlink(taken, &link).unwrap();
    assert_eq!(make_at(link.clone()).unwrap_err().kind(), io::ErrorKind::AlreadyExists);
    assert!(own(&link).is_err(), "a link is not followed");
}

/// Every kind of content can be compared, and only a whole moment of ours can ever be emptied: a raw state of an old
/// version, another program's file, a damaged and a cut one have no `Known`. (That `retire` takes nothing less is the
/// compiler's to say: the examples at the top of the module.)
#[test]
fn raw_and_foreign_contents_compare_but_never_empty() {
    let d = TestDir::new("owned-contents");
    let good = moment(1);
    let with = |at: usize| {
        let mut b = good.clone();
        b[at] ^= 1;
        b
    };
    let mut large = good.clone();
    large[8..16].copy_from_slice(&(crate::state_file::MAX_STATE as u64 + 1).to_le_bytes());
    let refused: [(&str, Vec<u8>, fn(&StateError) -> bool); 8] = [
        ("a raw state", vec![7; 300_000], |e| matches!(e, StateError::Unknown)),
        ("another program's", b"\x89PNG something".to_vec(), |e| matches!(e, StateError::Unknown)),
        ("empty", Vec::new(), |e| matches!(e, StateError::Unknown)),
        ("cut short", good[..good.len() - 1].to_vec(), |e| matches!(e, StateError::Truncated)),
        ("damaged", with(good.len() - 1), |e| matches!(e, StateError::Checksum)),
        ("a wrong sum", with(29), |e| matches!(e, StateError::Checksum)),
        ("something behind it", [good.as_slice(), b"x"].concat(), |e| matches!(e, StateError::Checksum)),
        ("too large", large, |e| matches!(e, StateError::TooLarge)),
    ];
    for (what, bytes, kind) in &refused {
        let e = Known::of(bytes).unwrap_err();
        assert!(kind(&e), "{what}: {e:?}");
        let path = d.join(what);
        put(&path, bytes);
        let found = own(&path).unwrap();
        assert_eq!(found.content().unwrap(), Content::of(bytes), "{what}");
        assert_eq!(found.read(1 << 20).unwrap(), (bytes.clone(), Content::of(bytes)), "{what}");
        assert!(matches!(confirm(&found, &Content::of(bytes)), Confirmed::Settled(_)), "{what}: it can be a successor");
        assert!(matches!(confirm(&found, &Content::of(&good)), Confirmed::Changed), "{what}: and is not another");
    }
    assert_eq!(Known::of(&good).unwrap().content(), &Content::of(&good));
}

/// The new Continue has its name, and the folder's sync failed. Then another program changes bytes in that same file, of
/// the same length and with the time put back, once to something damaged and once to another whole moment. It is not taken
/// for ours, and neither is one that lies under the name instead of ours.
#[test]
fn a_changed_successor_is_never_confirmed() {
    let ours = moment(2);
    for (what, theirs) in [("damaged", vec![0u8; 4096]), ("another moment", moment(3))] {
        let d = TestDir::new("owned-confirm");
        let auto = d.join(AUTO);
        let mut made = make(&d, AUTO.as_ref(), Kind::New).unwrap();
        made.append(&ours).unwrap();
        made.finish(&ours).unwrap();
        let (own, want) = made.publish(&auto).map_err(|e| e.1).unwrap();
        for errno in [libc::EINVAL, libc::EIO, libc::EPERM, libc::ENOMEM] {
            let (asked, _) = record(move |step, _| ["sync_dir", "sync_fs"].contains(&step).then_some(errno), || confirm(&own, &want));
            assert!(matches!(asked, Confirmed::Unproven(_)), "{what}, {errno}: {asked:?}");
        }
        let (asked, _) = record(|step, _| (step == "open_dir").then_some(libc::EMFILE), || confirm(&own, &want));
        assert!(matches!(asked, Confirmed::Unproven(_)), "{what}: {asked:?}");
        let ident = own.ident().unwrap();
        change(&auto, 0, &theirs, true);
        assert_eq!(own.ident().unwrap(), ident, "{what}: the same file, length and time");
        assert!(matches!(confirm(&own, &want), Confirmed::Changed), "{what}");
        // The same bytes in another file: also not ours.
        fs::rename(&auto, d.join("moved")).unwrap();
        change(&d.join("moved"), 0, &ours, true);
        put(&auto, &ours);
        assert!(matches!(confirm(&own, &want), Confirmed::Changed), "{what}: another file under the name");
        assert!(matches!(placed(&own), Durable::Unproven(_)), "{what}");
    }
}

/// The old moment is about to be emptied, its successor proven. While the old one is compared (up to 40 MB, that takes a
/// while) the successor changes, same file, length and time: the old one stays, under its own name again.
#[test]
fn a_changed_successor_is_never_confirmed_at_the_last_check() {
    let (old, new) = (moment(1), moment(2));
    let d = TestDir::new("owned-last-check");
    let (auto, taken) = (d.join(AUTO), d.join("Game.pstate.auto.z.taken"));
    let now = {
        put(&taken, &old);
        put_new(&d, AUTO, &new).unwrap()
    };
    for (what, at) in [("after the old one was read", "before_last_check"), ("while it is read", "after_first_old_block"), ("before that", "first_stat")] {
        let (a, theirs) = (auto.clone(), moment(3));
        let after = settled(&now, &new);
        let (done, log) = record(
            move |step, _| {
                if step == at {
                    change(&a, 0, &theirs, true);
                }
                None
            },
            || retire(own(&taken).unwrap(), &Known::of(&old).unwrap(), after),
        );
        let Retired::SuccessorChanged(kept, Ok(())) = done else { panic!("{what}: {done:?}") };
        assert_eq!(kept.path(), taken, "{what}");
        assert_eq!(fs::read(&taken).unwrap(), old, "{what}");
        assert!(log.iter().all(|e| e.step != "empty"), "{what}");
        change(&auto, 0, &new, true);
    }
    // Its old name was given away meanwhile: it keeps the private one, whole.
    let (a, t, after) = (auto.clone(), taken.clone(), settled(&now, &new));
    let (done, _) = record(
        move |step, _| {
            if step == "before_last_check" {
                change(&a, 0, b"x", true);
                put(&t, b"theirs");
            }
            None
        },
        || retire(own(&taken).unwrap(), &Known::of(&old).unwrap(), after),
    );
    let Retired::SuccessorChanged(kept, Err(Moved::Not(_))) = done else { panic!("{done:?}") };
    assert_eq!((kind_of(kept.path()), fs::read(kept.path()).unwrap()), (Some(Kind::Out), old));
    assert_eq!(fs::read(&taken).unwrap(), b"theirs");
}

/// The old moment itself is written to, in the very part that has been read already: the content that was read is the known
/// one, and only the length and time from before the first byte tell. It is kept.
#[test]
fn an_old_moment_changed_while_it_is_compared_is_kept() {
    let (old, new) = (moment(1), moment(2));
    for (at, expected) in [("first_stat", Kept::Content), ("after_first_old_block", Kept::Touched), ("before_last_check", Kept::Touched), ("last_stat", Kept::Touched)] {
        for grow in [false, true] {
            let what = format!("{at}, grow {grow}");
            let d = TestDir::new("owned-old-changes");
            let taken = d.join("Game.pstate.auto.z.taken");
            put(&taken, &old);
            let now = put_new(&d, AUTO, &new).unwrap();
            let after = settled(&now, &new);
            let dir = d.to_path_buf();
            let (done, log) = record(
                move |step, _| {
                    if step == at {
                        let out = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).find(|p| kind_of(p) == Some(Kind::Out)).unwrap();
                        if grow { add(&out, b"THEIRS") } else { change(&out, 100, b"THEIRS", false) }
                    }
                    None
                },
                || retire(own(&taken).unwrap(), &Known::of(&old).unwrap(), after),
            );
            // Read to one byte past the old length, a file that grew on the way is another content already.
            let expected = if grow && at == "after_first_old_block" { Kept::Content } else { expected };
            let Retired::Kept(kept, why) = done else { panic!("{what}: {done:?}") };
            assert_eq!(why, expected, "{what}");
            let held = fs::read(kept.path()).unwrap();
            assert!(held.len() >= old.len() && held.windows(6).any(|w| w == b"THEIRS"), "{what}");
            assert!(log.iter().all(|e| e.step != "empty"), "{what}");
        }
    }
}

/// A file with a second name (older versions made hard links for Previous quit) would lose the content under both. Also when
/// the name is added while the file is compared, and when the successor is that same file.
#[test]
fn a_moment_with_a_second_name_is_never_emptied() {
    let (old, new) = (moment(1), moment(2));
    let d = TestDir::new("owned-second-name");
    let (taken, second) = (d.join("Game.pstate.auto.z.taken"), d.join("Game.pstate.auto.z.prev"));
    let now = put_new(&d, AUTO, &new).unwrap();
    let known = Known::of(&old).unwrap();
    put(&taken, &old);
    fs::hard_link(&taken, &second).unwrap();
    let done = retire(own(&taken).unwrap(), &known, settled(&now, &new));
    let Retired::Kept(kept, Kept::SecondName) = done else { panic!("{done:?}") };
    assert_eq!((fs::read(kept.path()).unwrap(), fs::read(&second).unwrap()), (old.clone(), old.clone()));
    fs::remove_file(&second).unwrap();

    let (dir, s, after) = (d.to_path_buf(), second.clone(), settled(&now, &new));
    let (done, _) = record(
        move |step, _| {
            if step == "before_last_check" {
                let out = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).find(|p| kind_of(p) == Some(Kind::Out)).unwrap();
                fs::hard_link(out, &s).unwrap();
            }
            None
        },
        || retire(kept, &known, after),
    );
    let Retired::Kept(kept, Kept::Touched) = done else { panic!("{done:?}") };
    assert_eq!((fs::read(kept.path()).unwrap(), fs::read(&second).unwrap()), (old.clone(), old.clone()));

    let itself = own(&d.join(AUTO)).unwrap();
    let as_successor = own(&d.join(AUTO)).unwrap();
    let done = retire(itself, &Known::of(&new).unwrap(), settled(&as_successor, &new));
    assert!(matches!(done, Retired::Kept(_, Kept::Successor)), "{done:?}");
    assert!(is_there(&d, &new));

    let mut made = make(&d, AUTO.as_ref(), Kind::New).unwrap();
    made.append(&new).unwrap();
    fs::hard_link(made.path(), d.join("theirs")).unwrap();
    assert!(matches!(discard(made, &new), Retired::Kept(_, Kept::SecondName)));
    assert_eq!(fs::read(d.join("theirs")).unwrap(), new);
}

/// The order that a power cut asks for, read off the steps themselves: a file is synced again after its rename and before
/// its folder; the folder it went to comes before the one it left; the old moment's length and time are taken before its
/// first byte, the successor is proven whole after the old one was compared, and nothing comes between the last look at the
/// old one and its emptying.
#[test]
fn the_steps_come_in_the_order_a_power_cut_asks_for() {
    let (old, new) = (moment(1), moment(2));
    let d = TestDir::new("owned-order");
    let (a, b) = (d.join("a"), d.join("b"));
    fs::create_dir(&a).unwrap();
    fs::create_dir(&b).unwrap();
    let (here, there) = (a.join(AUTO), b.join("Game.pstate.auto.z.taken"));
    put(&here, &old);
    let mut moved = own(&here).unwrap();
    let (done, log) = record(|_, _| None, || move_own(&mut moved, &there));
    done.unwrap();
    in_order(&log, &[("rename", &there), ("sync_file", &there), ("sync_file", &there), ("sync_dir", &b), ("sync_dir", &b), ("sync_dir", &a), ("sync_dir", &a)]);

    // The folder it left failed: the next proof still asks for that one.
    let from = b.clone();
    let (done, _) = record(move |step, p| (step == "sync_dir" && p == from).then_some(libc::EIO), || move_own(&mut moved, &here));
    assert!(matches!(done, Err(Moved::Unconfirmed(_))), "{done:?}");
    assert_eq!(moved.path(), here);
    let (asked, log) = record(|_, _| None, || confirm(&moved, &Content::of(&old)));
    assert!(matches!(asked, Confirmed::Settled(_)));
    in_order(&log, &[("sync_file", &here), ("sync_dir", &a), ("sync_dir", &b), ("read", &here), ("settled", &here)]);

    let (now, log) = record(|_, _| None, || put_new(&a, "New.pstate.auto.z", &new).unwrap());
    let auto = a.join("New.pstate.auto.z");
    let private = log.iter().find(|e| e.step == "make").unwrap().path.clone();
    in_order(&log, &[("make", &private), ("write", &private), ("sync_file", &private), ("sync_dir", &a), ("forget_pages", &private), ("read", &private), ("rename", &auto), ("sync_file", &auto), ("sync_file", &auto), ("sync_dir", &a), ("sync_dir", &a), ("read", &auto), ("settled", &auto)]);

    let after = settled(&now, &new);
    let (done, log) = record(|_, _| None, || retire(moved, &Known::of(&old).unwrap(), after));
    assert!(matches!(done, Retired::Emptied(None)));
    let out = log.iter().find(|e| e.step == "empty").unwrap().path.clone();
    assert_eq!(kind_of(&out), Some(Kind::Out));
    in_order(&log, &[("rename", &out), ("sync_file", &out), ("sync_dir", &a), ("open_to_empty", &out), ("first_stat", &out), ("after_first_old_block", &out), ("read", &out), ("before_last_check", &auto), ("sync_file", &auto), ("sync_dir", &a), ("read", &auto), ("settled", &auto), ("last_stat", &out), ("empty", &out)]);
    let at = |step: &str| log.iter().rposition(|e| e.step == step).unwrap();
    assert_eq!(at("empty"), at("last_stat") + 1);
    assert_eq!(log.iter().filter(|e| e.step == "read").next_back().unwrap().path, auto, "the last content that is read is the successor's");
}

/// A moment is only moved to a name that is free, and only if it is the one that was opened. What lies under either name by
/// then keeps its bytes; one that was moved by mistake goes back.
#[test]
fn a_foreign_file_is_never_replaced_or_carried_off() {
    let ours = moment(1);
    let fresh = |label: &str| {
        let d = TestDir::new(label);
        put(&d.join("from"), &ours);
        let own = own(&d.join("from")).unwrap();
        (d, own)
    };
    // The new name is taken, by a file, a link to nowhere or a folder.
    for what in ["file", "link", "folder"] {
        let (d, mut own) = fresh("owned-taken");
        let to = d.join("to");
        match what {
            "file" => put(&to, b"theirs"),
            "link" => std::os::unix::fs::symlink("nowhere", &to).unwrap(),
            _ => fs::create_dir(&to).unwrap(),
        }
        let Err(Moved::Not(e)) = move_own(&mut own, &to) else { panic!("{what}") };
        assert_eq!(e.kind(), io::ErrorKind::AlreadyExists, "{what}");
        assert_eq!((own.path(), fs::read(d.join("from")).unwrap()), (&*d.join("from"), ours.clone()), "{what}");
        if what == "file" {
            assert_eq!(fs::read(&to).unwrap(), b"theirs");
        }
    }
    // Ours was swapped for another file: before our look, and between the look and the rename.
    for at in ["look", "rename"] {
        for name_taken_again in [false, true] {
            let what = format!("{at}, {name_taken_again}");
            let (d, mut own) = fresh("owned-swapped");
            let (dir, mut n) = (d.to_path_buf(), 0);
            let (done, _) = record(
                move |step, _| {
                    if step == at && n == 0 {
                        n = 1;
                        fs::rename(dir.join("from"), dir.join("elsewhere")).unwrap();
                        put(&dir.join("from"), b"theirs");
                    } else if step == "rename" && n == 1 && name_taken_again {
                        n = 2;
                        put(&dir.join("from"), b"more of theirs");
                    }
                    None
                },
                || move_own(&mut own, &d.join("to")),
            );
            let Err(Moved::Swapped(now_at)) = done else { panic!("{what}: {done:?}") };
            assert!(is_there(&d, &ours), "{what}");
            let stranded = at == "rename" && name_taken_again;
            assert_eq!(now_at.as_ref().map(|s| s.path.clone()), stranded.then(|| d.join("to")), "{what}");
            assert_eq!(fs::read(now_at.map_or(d.join("from"), |s| s.path)).unwrap(), b"theirs", "{what}");
            if stranded {
                assert_eq!(fs::read(d.join("from")).unwrap(), b"more of theirs", "{what}");
            }
            assert_eq!(own.path(), d.join("from"), "{what}");
        }
    }
    // A card that can't rename without replacing: nothing moves, there is no other way round it.
    let (d, mut own) = fresh("owned-cant");
    let (done, log) = record(|step, _| (step == "rename").then_some(libc::EINVAL), || move_own(&mut own, &d.join("to")));
    assert!(matches!(done, Err(Moved::Not(_))));
    assert_eq!(tree(&d), [("from".to_string(), ours.clone())]);
    assert_eq!(log.iter().filter(|e| e.step == "rename").count(), 1);
    // A moment put aside whose private name leads elsewhere by the time it would be emptied.
    let now = put_new(&d, AUTO, &moment(2)).unwrap();
    let after = settled(&now, &moment(2));
    let dir = d.to_path_buf();
    let (done, _) = record(
        move |step, p| {
            if step == "open_to_empty" {
                fs::rename(p, dir.join("elsewhere")).unwrap();
                put(p, &moment(1));
            }
            None
        },
        || retire(own, &Known::of(&ours).unwrap(), after),
    );
    assert!(matches!(done, Retired::Swapped(_, None)), "{done:?}");
    assert_eq!(tree(&d).iter().filter(|(_, b)| *b == ours).count(), 2, "both files are whole");
}

/// The file is swapped right before it is renamed, and its name is taken once more before the wrong one can go back. Wherever
/// that happens, the caller is told where the other program's file is now and has it open, and every file is whole.
#[test]
fn a_file_carried_off_is_handed_to_the_caller() {
    let (old, new) = (moment(1), moment(2));
    let (theirs, more) = (&b"theirs, cut sho"[..], &b"a third file"[..]);
    // The rename that goes wrong: into the private name, back from it, and away with the empty file.
    for (nth, what) in [(1, "aside"), (2, "back"), (2, "away")] {
        let d = TestDir::new("owned-carried");
        let taken = d.join("Game.pstate.auto.z.taken");
        put(&taken, &old);
        let now = put_new(&d, AUTO, &new).unwrap();
        let after = settled(&now, &new);
        let (dir, mut seen, mut name) = (d.to_path_buf(), 0, PathBuf::new());
        let hook = move |step: &'static str, path: &Path| {
            if step == "before_last_check" && what == "back" {
                change(&dir.join(AUTO), 300_000, b"other bytes", true);
            }
            if step == "rename" {
                seen += 1;
                if seen == nth {
                    name = if nth == 1 {
                        dir.join("Game.pstate.auto.z.taken")
                    } else {
                        fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).find(|p| kind_of(p) == Some(Kind::Out)).unwrap()
                    };
                    fs::rename(&name, dir.join("elsewhere")).unwrap();
                    put(&name, theirs);
                } else if seen == nth + 1 {
                    assert_eq!(path, name, "the way back");
                    put(&name, more);
                }
            }
            None
        };
        let (done, _) = record(hook, || retire(own(&taken).unwrap(), &Known::of(&old).unwrap(), after));
        let stray = match (what, done) {
            ("aside", Retired::Swapped(_, Some(stray))) => stray,
            ("back", Retired::SuccessorChanged(_, Err(Moved::Swapped(Some(stray))))) => stray,
            ("away", Retired::Emptied(Some(stray))) => stray,
            (_, done) => panic!("{what}: nobody says where the other program's file is: {done:?}"),
        };
        assert_eq!(fs::read(&stray.path).unwrap(), theirs, "{what}");
        assert_eq!(stray.why.kind(), io::ErrorKind::AlreadyExists, "{what}");
        assert!(is_there(&d, more), "{what}");
        assert_eq!(fs::read(d.join("elsewhere")).unwrap(), if what == "away" { Vec::new() } else { old.clone() }, "{what}");
        // It is known by the open file, so it can be put where the player finds it.
        let mut file = stray.file.unwrap();
        move_own(&mut file, &d.join("Game.pstate.auto.z.kept0")).unwrap();
        assert_eq!(fs::read(d.join("Game.pstate.auto.z.kept0")).unwrap(), theirs, "{what}");
    }
    // It went back, and the card didn't confirm it: that is said too.
    let d = TestDir::new("owned-carried-back");
    put(&d.join("from"), &old);
    let mut ours = own(&d.join("from")).unwrap();
    let (dir, mut n) = (d.to_path_buf(), 0);
    let hook = move |step: &'static str, _: &Path| {
        if step == "rename" {
            n += 1;
            if n == 1 {
                fs::rename(dir.join("from"), dir.join("elsewhere")).unwrap();
                put(&dir.join("from"), theirs);
            }
        }
        (step == "sync_dir").then_some(libc::EIO)
    };
    let (done, _) = record(hook, || move_own(&mut ours, &d.join("to")));
    let Err(Moved::Swapped(Some(stray))) = done else { panic!("{done:?}") };
    assert_eq!((stray.path, stray.why.raw_os_error()), (d.join("from"), Some(libc::EIO)));
    assert_eq!(fs::read(d.join("from")).unwrap(), theirs);
}

/// Another file gets the private name at the very last moment, before the old moment is emptied and before the empty file is
/// put away. The emptying goes to the file that was compared, not to the name, and nothing is removed.
#[test]
fn a_file_that_takes_the_name_at_the_last_moment_stays_whole() {
    let (old, new) = (moment(1), moment(2));
    for at in ["last_stat", "empty", "make_dir"] {
        let d = TestDir::new("owned-last-swap");
        let taken = d.join("Game.pstate.auto.z.taken");
        put(&taken, &old);
        let now = put_new(&d, AUTO, &new).unwrap();
        let after = settled(&now, &new);
        let dir = d.to_path_buf();
        let (done, _) = record(
            move |step, _| {
                if step == at {
                    let out = fs::read_dir(&dir).unwrap().map(|e| e.unwrap().path()).find(|p| kind_of(p) == Some(Kind::Out)).unwrap();
                    fs::rename(&out, dir.join("elsewhere")).unwrap();
                    put(&out, b"theirs");
                }
                None
            },
            || retire(own(&taken).unwrap(), &Known::of(&old).unwrap(), after),
        );
        assert!(matches!(done, Retired::Emptied(None)), "{at}: {done:?}");
        assert!(is_there(&d, b"theirs"), "{at}");
        assert_eq!(fs::read(d.join("elsewhere")).unwrap(), b"", "{at}: ours, the one that was compared");
        assert_eq!(fs::read(d.join(AUTO)).unwrap(), new, "{at}");
    }
}

/// The kernel reports a failed write-back once and then takes the pages for written. The sync after that says yes, so what
/// is compared from then on has to come from the card.
#[test]
fn after_a_failed_sync_the_proof_reads_from_the_card() {
    let d = TestDir::new("owned-doubt");
    let new = moment(2);
    let now = put_new(&d, AUTO, &new).unwrap();
    let read_from_card = |log: &[Entry]| log.iter().any(|e| e.step == "forget_pages");
    let (_, log) = record(|_, _| None, || settled(&now, &new));
    assert!(!read_from_card(&log));
    let (asked, _) = record(|step, _| (step == "sync_file").then_some(libc::EIO), || confirm(&now, &Content::of(&new)));
    assert!(matches!(asked, Confirmed::Unproven(_)));
    let (after, log) = record(|_, _| None, || settled(&now, &new));
    in_order(&log, &[("sync_file", &d.join(AUTO)), ("forget_pages", &d.join(AUTO)), ("read", &d.join(AUTO))]);
    let (_, log) = record(|_, _| None, || confirm(&after.own, &after.want));
    assert!(read_from_card(&log), "the proof passes the doubt on");
}

/// A Continue replaced by a new one, ended or refused at every single step: the old moment or the new one is there whole
/// each time, the new one from the moment it is proven, and what another program has in the folder stays.
#[test]
fn a_moment_is_there_after_an_end_or_an_error_at_every_step() {
    let (old, new) = (moment(1), moment(2));
    let replace = |d: &Path| -> io::Result<bool> {
        let auto = d.join(AUTO);
        let mut before = own(&auto)?;
        move_own(&mut before, &d.join("Game.pstate.auto.z.taken")).map_err(|e| io::Error::other(format!("{e:?}")))?;
        let mut made = make(d, AUTO.as_ref(), Kind::New)?;
        if let Err(e) = made.append(&new).and_then(|()| made.finish(&new)) {
            discard(made, &new);
            return Err(e);
        }
        let (now, want) = match made.publish(&auto) {
            Ok(n) => n,
            Err((made, e)) => {
                discard(made, &new);
                return Err(io::Error::other(format!("{e:?}")));
            }
        };
        let Confirmed::Settled(after) = confirm(&now, &want) else { return Err(io::Error::other("not proven")) };
        Ok(matches!(retire(before, &Known::of(&old).unwrap(), after), Retired::Emptied(None)))
    };
    let start = |label: &str| {
        let d = TestDir::new(label);
        put(&d.join(AUTO), &old);
        put(&d.join(format!(".pui-{}-{:032x}.new", family_of(AUTO.as_ref()), 1)), &new[..1000]);
        put(&d.join("theirs"), b"theirs");
        d
    };
    let d = start("owned-grid");
    let (done, whole) = record(|_, _| None, || replace(&d));
    assert!(done.unwrap());
    assert_eq!((fs::read(d.join(AUTO)).unwrap(), is_there(&d, &old)), (new.clone(), false));
    assert_eq!(fs::read(d.join("theirs")).unwrap(), b"theirs");
    assert!(is_there(&d, &new[..1000]), "the found private file");
    assert!(whole.len() > 40, "{}", whole.len());
    let proven = whole.iter().position(|e| e.step == "settled").unwrap();
    /// Stands for the end of the process: nothing in these steps does anything on the way out.
    struct End;
    // A point between two steps throws its error away (`point` in owned.rs): only the end of the process says anything there.
    const MARKS: [&str; 8] =
        ["before_measure", "before_read", "forget_pages", "settled", "before_last_check", "before_write", "after_last_part", "before_discard"];
    for errno in [0, libc::ENOSPC, libc::EIO, libc::EMFILE] {
        for i in 0..whole.len() {
            if errno != 0 && MARKS.contains(&whole[i].step) {
                continue;
            }
            let what = format!("step {i} ({}), {errno}", whole[i].step);
            let d = start("owned-grid");
            let mut n = 0;
            let hook = move |_: &'static str, _: &Path| {
                n += 1;
                (n == i + 1).then(|| if errno == 0 { std::panic::resume_unwind(Box::new(End)) } else { errno })
            };
            let done = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| record(hook, || replace(&d)).0));
            assert_eq!(done.is_err(), errno == 0, "{what}");
            let (o, n) = (is_there(&d, &old), is_there(&d, &new));
            assert!(o || n, "{what}: no moment left");
            // An error may be of no consequence (a point between two steps), then the whole way was gone.
            let in_place = fs::read(d.join(AUTO)).is_ok_and(|b| b == new);
            assert!(o || (in_place && (errno != 0 || i > proven)), "{what}: the old one went before the new one was proven");
            if i > proven {
                assert_eq!(fs::read(d.join(AUTO)).unwrap(), new, "{what}");
            }
            assert_eq!(fs::read(d.join("theirs")).unwrap(), b"theirs", "{what}");
            assert!(is_there(&d, &new[..1000]), "{what}: the found private file");
        }
    }
}

/// Only for `a_killed_player_leaves_a_whole_moment`: the process that is killed.
#[test]
fn killed_while_replacing_a_moment() {
    let Some(dir) = std::env::var_os("POCKETUI_TEST_OWNED_DIR") else { return };
    let dir = PathBuf::from(dir);
    let mut before = own(&dir.join(AUTO)).unwrap();
    move_own(&mut before, &dir.join("Game.pstate.auto.z.taken")).unwrap();
    let now = put_new(&dir, AUTO, &moment(2)).unwrap();
    retire(before, &Known::of(&moment(1)).unwrap(), settled(&now, &moment(2)));
}

/// The same with a real process and a real SIGKILL, at one step of each kind.
#[test]
fn a_killed_player_leaves_a_whole_moment() {
    use std::os::unix::process::ExitStatusExt;
    let (old, new) = (moment(1), moment(2));
    let run = |d: &Path, at: u32, log: Option<&Path>| {
        let mut c = std::process::Command::new(std::env::current_exe().unwrap());
        c.args(["--exact", "fsutil::owned::tests::killed_while_replacing_a_moment", "--test-threads=1"]);
        c.env("POCKETUI_TEST_OWNED_DIR", d).env("POCKETUI_TEST_KILL_AT", at.to_string());
        if let Some(log) = log {
            c.env("POCKETUI_TEST_KILL_LOG", log);
        }
        c.output().unwrap()
    };
    let (d, logs) = (TestDir::new("owned-kill"), TestDir::new("owned-kill-log"));
    put(&d.join(AUTO), &old);
    let log = logs.join("steps");
    let out = run(&d, u32::MAX, Some(&log));
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
    assert_eq!(fs::read(d.join(AUTO)).unwrap(), new);
    let steps = fs::read_to_string(&log).unwrap();
    let last = |name: &str| steps.lines().rev().find_map(|l| l.split_once(' ').filter(|(_, s)| *s == name)).unwrap_or_else(|| panic!("no {name}")).0.parse().unwrap();
    for name in ["write", "between_parts", "settled", "before_last_check", "empty", "make_dir"] {
        let d = TestDir::new("owned-kill");
        put(&d.join(AUTO), &old);
        let out = run(&d, last(name), None);
        assert_eq!(out.status.signal(), Some(libc::SIGKILL), "{name}");
        assert!(is_there(&d, &old) || fs::read(d.join(AUTO)).is_ok_and(|b| b == new), "{name}");
    }
}

/// Where a rename without replacing works both ways, moments can be moved. The two probe files stay and serve again, also
/// on a full card and after an end between the renames; one that holds something else is left alone.
#[test]
fn a_card_that_can_do_it_is_asked_with_the_same_two_files() {
    let d = TestDir::new("owned-probe");
    assert_eq!(probe(&d), Volume::Swap);
    let files = tree(&d);
    assert_eq!(files.iter().map(|(_, b)| b.as_slice()).collect::<Vec<_>>(), PROBE);
    let full = |step: &'static str, _: &Path| ["make", "write"].contains(&step).then_some(libc::ENOSPC);
    assert_eq!(record(full, || probe(&d)).0, Volume::Swap, "nothing is written the second time");
    assert_eq!(tree(&d), files);
    // Ended while the file had the free name.
    let a = d.join(&files[0].0);
    let c = d.join(format!("{}-c", files[0].0.strip_suffix("-a").unwrap()));
    fs::rename(&a, &c).unwrap();
    assert_eq!(probe(&d), Volume::Swap);
    assert_eq!(tree(&d), files);
    // A power cut emptied one.
    put(&a, b"");
    assert_eq!(probe(&d), Volume::Swap);
    assert_eq!((tree(&d).len(), fs::read(&a).unwrap()), (4, Vec::new()));
    // The random part may begin like the ending of a name.
    let d = TestDir::new("owned-probe-a");
    let name = |end: &str| d.join(format!(".pui-probe-a{:031x}-{end}", 5));
    make_probe_file(&name("a"), PROBE[0]).unwrap();
    make_probe_file(&name("b"), PROBE[1]).unwrap();
    fs::rename(name("a"), name("c")).unwrap();
    assert_eq!(probe(&d), Volume::Swap);
    assert_eq!(tree(&d).iter().map(|(n, _)| d.join(n)).collect::<Vec<_>>(), [name("a"), name("b")]);
}

/// Both answers count. exFAT on Linux 4.9 (a handheld we ship for) says `EEXIST` for a name that is taken, so a card asked
/// only that would pass, and `EINVAL` for a free one: no moment could ever be put aside there. The other ways a card can
/// fail are here too, and which of them are asked again.
#[test]
fn a_card_that_only_refuses_a_taken_name_is_fixed() {
    let cant = |v: &Volume| matches!(v, Volume::Fixed(Why::Cant(_)));
    let trouble = |v: &Volume| matches!(v, Volume::Fixed(Why::Trouble(_)));
    let d = TestDir::new("owned-probe-fixed");
    let free_refused = |errno: i32| move |step: &'static str, to: &Path| (step == "rename" && !to.exists()).then_some(errno);
    let (v, log) = record(free_refused(libc::EINVAL), || probe(&d));
    let answers: Vec<i32> = log.iter().filter(|e| e.step == "rename").map(|e| e.errno).collect();
    assert_eq!(answers, [libc::EEXIST, libc::EINVAL], "the taken name was refused as it should be");
    assert!(cant(&v), "{v:?}");
    let files = tree(&d);
    assert_eq!(files.iter().map(|(_, b)| b.as_slice()).collect::<Vec<_>>(), PROBE, "both files are as they were");
    for errno in [libc::ENOSYS, libc::ENOTSUP, libc::EPERM] {
        assert!(cant(&record(free_refused(errno), || probe(&d)).0), "{errno}");
    }
    for errno in [libc::EIO, libc::ENOSPC] {
        assert!(trouble(&record(free_refused(errno), || probe(&d)).0), "{errno}");
    }
    // No rename of that kind at all.
    assert!(cant(&record(|step, _| (step == "rename").then_some(libc::EINVAL), || probe(&d)).0));
    // One that replaces all the same.
    let replaces = |step: &'static str, to: &Path| {
        if step == "rename" && to.exists() {
            fs::remove_file(to).unwrap();
        }
        None
    };
    let (v, _) = record(replaces, || probe(&d));
    assert!(cant(&v), "{v:?}");
    // A folder that can't be synced, or can't be right now.
    let d = TestDir::new("owned-probe-sync");
    assert_eq!(probe(&d), Volume::Swap);
    let sync = |errno: i32| move |step: &'static str, _: &Path| ["sync_dir", "sync_fs"].contains(&step).then_some(errno);
    assert!(cant(&record(sync(libc::EINVAL), || probe(&d)).0));
    assert!(trouble(&record(sync(libc::EIO), || probe(&d)).0));
    assert_eq!(probe(&d), Volume::Swap, "the files are back under their names");
    // Trouble isn't remembered, an answer is.
    let d = TestDir::new("owned-probe-memory");
    let asked = std::sync::Mutex::default();
    assert!(trouble(&record(|step, _| (step == "make").then_some(libc::ENOSPC), || volume_once(&d, &asked)).0));
    assert_eq!(volume_once(&d, &asked), Volume::Swap);
    let (v, log) = record(|_, _| None, || volume_once(&d, &asked));
    assert_eq!((v, log.len()), (Volume::Swap, 0));
}

/// exFAT on Linux 4.9 without hard links: moments move there too, never over another file, and also while a card with links
/// but without that rename stays fixed.
#[test]
fn a_card_with_neither_way_moves_files_under_the_lock() {
    let d = TestDir::new("owned-old-exfat");
    let card = crate::fsutil::no_way::old_exfat();
    let started = std::time::Instant::now();
    assert_eq!(probe(&d), Volume::Swap);
    // Ended while the file had the free name. The random part may begin like the ending of a name.
    let made = tree(&d);
    let name = |end: &str| d.join(format!(".pui-probe-a{:031x}-{end}", 5));
    fs::rename(d.join(&made[0].0), name("c")).unwrap();
    fs::rename(d.join(&made[1].0), name("b")).unwrap();
    assert_eq!(probe(&d), Volume::Swap);
    assert_eq!(tree(&d).len(), 2, "nothing but the two files, back under their names");
    assert!(started.elapsed() < crate::testutil::timeout(std::time::Duration::from_secs(5)), "the question waits for no lock of its own");
    let (ours, theirs) = (moment(1), moment(2));
    put(&d.join("from"), &ours);
    let mut own = own(&d.join("from")).unwrap();
    // Another program's file arrives after the one-step rename was refused.
    let to = d.join("to");
    let (put_at, bytes) = (to.clone(), theirs.clone());
    let arrives = move |step: &'static str, _: &Path| {
        if step == "rename_looking" {
            put(&put_at, &bytes);
        }
        None
    };
    let (done, _) = record(arrives, || move_own(&mut own, &to));
    assert!(matches!(done, Err(Moved::Not(e)) if e.kind() == io::ErrorKind::AlreadyExists));
    assert!(fs::read(&to).unwrap() == theirs && fs::read(d.join("from")).unwrap() == ours);
    move_own(&mut own, &d.join("free")).unwrap();
    assert!(own.in_place().unwrap() && fs::read(d.join("free")).unwrap() == ours);
    // Trouble with the link says nothing about the card.
    let trouble = |step: &'static str, _: &Path| (step == "link").then_some(libc::EIO);
    assert!(matches!(record(trouble, || move_own(&mut own, &d.join("next"))).0, Err(Moved::Not(_))));
    drop(card);
    assert!(tree(&d).iter().all(|(n, _)| !n.starts_with(".pui-link-")));
}

/// Older kernels answer `syncfs` with yes whatever happened, so there it proves nothing.
#[test]
fn a_whole_file_system_sync_only_counts_where_it_reports_errors() {
    for (release, yes) in [("4.4.189", false), ("4.9.170", false), ("5.7.19-x", false), ("5.8.0", true), ("5.10.226", true), ("6.8.0-149-generic", true), ("7.2", true), ("", false)] {
        assert_eq!(syncfs_reports_errors(release), yes, "{release}");
    }
}

/// A system that ends a program for a call it doesn't allow ends the child, not the player.
#[test]
fn a_call_that_ends_the_program_is_tried_in_a_child() {
    assert!(a_child_survives(|| ()));
    // SAFETY: raise(2) in the child.
    assert!(!a_child_survives(|| unsafe {
        libc::raise(libc::SIGKILL);
    }));
    assert!(renameat2_is_allowed());
}

#[test]
fn private_names_carry_the_family_and_fit_every_card() {
    let names = ["Game.pstate.auto.z", "Game.pstate.auto", "Game.pstate.auto.z.taken", "Game.pstate.auto.z.prev", "Game.pstate.auto.z.kept12", "Game.pstate.auto.taken.retry"];
    let family = family_of(names[0].as_ref());
    for n in names {
        assert_eq!(family_of(n.as_ref()), family, "{n}");
        for kind in Kind::ALL {
            let private = private_name(n.as_ref(), kind).unwrap();
            assert_eq!((family_of(&private), kind_of(Path::new(&private))), (family.clone(), Some(kind)));
            assert!(private.len() <= 59);
        }
    }
    let long = "G".repeat(240) + ".pstate.auto.z";
    assert!(private_name(long.as_ref(), Kind::Mark).unwrap().len() <= 59);
    assert_ne!(family_of("Other.pstate.auto.z".as_ref()), family);
    for other in [".pui-empty", ".pui-x-y.new", "Game.new", ".pui-0123456789abcdef-0123456789abcdef.out"] {
        assert_eq!(kind_of(Path::new(other)), None, "{other}");
    }
}
