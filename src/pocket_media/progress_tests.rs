//! The saved places under power cuts, I/O errors and everything done to them, with a simulated player and card
//! (`durable::sim`).

use super::super::journal::{Note, Why, MEANWHILE, RETRY, TELL_AFTER};
use super::*;
use crate::durable::sim::{self, Fault, Loss, Op};
use crate::testutil::TestDir;
use std::cell::RefCell;
use std::rc::Rc;

fn film(rel: &str) -> Media {
    Media { kind: Kind::Video, root: "vfat-1A2B3C4D".into(), rel: rel.into(), size: 700 << 20, mtime: 1_797_000_000, mark: "9f2c41d07be35a18".into() }
}

fn note(rel: &str, pos_ms: u64) -> Note {
    Note { item: film(rel), pos_ms, dur_ms: 1_440_000, done: false, audio: "ja".into(), sub: "en".into(), at: 1_798_290_000 }
}

fn store(data: &Path) -> Store {
    Store { stop_wait: Duration::from_millis(50), ..Store::new(data) }
}

/// A session that saves these places one after the other and ends.
fn play(data: &Path, places: &[(&str, u64)]) -> u64 {
    let mut session = store(data).begin(|| false).unwrap();
    for (rel, pos) in places {
        assert!(session.store(note(rel, *pos), Why::Switch, Instant::now()).unwrap().durable);
    }
    let number = session.number();
    assert!(session.finish(Instant::now()));
    number
}

fn places(view: &View) -> BTreeMap<String, u64> {
    view.items.iter().map(|i| (i.media.rel.clone(), i.pos_ms)).collect()
}

fn seen(data: &Path) -> BTreeMap<String, u64> {
    places(&store(data).look().unwrap())
}

fn of(places: &[(&str, u64)]) -> BTreeMap<String, u64> {
    places.iter().map(|(rel, pos)| (rel.to_string(), *pos)).collect()
}

/// Every file under `dir` with its bytes, the empty lock files left out.
fn tree(dir: &Path) -> BTreeMap<PathBuf, Vec<u8>> {
    let mut out = BTreeMap::new();
    let mut open = vec![dir.to_path_buf()];
    while let Some(d) = open.pop() {
        for e in std::fs::read_dir(d).unwrap().flatten() {
            if e.path().is_dir() {
                open.push(e.path());
            } else if e.file_name() != "lock" {
                out.insert(e.path().strip_prefix(dir).unwrap().to_path_buf(), std::fs::read(e.path()).unwrap());
            }
        }
    }
    out
}

fn segments(data: &Path) -> usize {
    tree(data).keys().filter(|p| p.extension().is_some_and(|e| e == "log")).count()
}

fn full_list() -> FromBackup {
    let items = (0..MAX_ITEMS).map(|i| {
        let media = film(&format!("Old/{i}.mkv"));
        (media.key(), Item { media, pos_ms: 1, dur_ms: 2, done: true, s: 9, n: 9, at: 0, audio: String::new(), sub: String::new() })
    });
    FromBackup(List { epoch: 77, next_s: 1, items: items.collect(), ..List::default() })
}

fn insert_plain(fat: bool) -> impl Fn(&mut sim::Card) {
    move |c| c.fat = fat
}

/// Three episodes in a row in one session, the power going at every single step, the change of segments included. Each
/// episode is where it was when its last entry was confirmed, or later. Taking the journal over changes nothing about it.
#[test]
fn three_episodes_in_one_session_all_keep_their_place() {
    for fat in [false, true] {
        let start = TestDir::new("media-abc");
        play(&start, &[("A", 1)]);
        let confirmed = RefCell::new(BTreeMap::new());
        let act = |data: &Path| {
            confirmed.borrow_mut().clear();
            let Ok(mut session) = store(data).begin(|| false) else { return };
            session.segment = 900;
            for (i, rel) in ["A", "A", "A", "B", "B", "C", "C", "C"].into_iter().enumerate() {
                let pos = 10 + i as u64;
                if session.store(note(rel, pos), Why::Tick, Instant::now()).unwrap().durable {
                    confirmed.borrow_mut().insert(rel.to_string(), pos);
                }
            }
        };
        sim::every_cut(&start, insert_plain(fat), act, |left, cut, loss| {
            let what = format!("fat {fat}, step {cut:?}, {loss:?}");
            let got = seen(left);
            assert!(got["A"] >= 1);
            for (rel, pos) in confirmed.borrow().iter() {
                assert!(got.get(rel).is_some_and(|g| g >= pos), "{what}: {rel} at {got:?}, confirmed at {pos}");
            }
            if cut.is_none() {
                assert_eq!(got, of(&[("A", 12), ("B", 14), ("C", 17)]), "{what}");
                assert!(segments(left) > 3, "it went through several segments");
            }
            assert_eq!(places(&store(left).adopt().unwrap()), got, "{what}");
            assert_eq!((seen(left), segments(left)), (got, 0), "{what}");
        });
    }
}

/// Going back is a newer place, not a worse one.
#[test]
fn going_back_in_a_film_is_kept() {
    let d = TestDir::new("media-back");
    play(&d, &[("A", 500), ("A", 100)]);
    assert_eq!(places(&store(&d).adopt().unwrap()), of(&[("A", 100)]));
    play(&d, &[("A", 40)]);
    assert_eq!((seen(&d), places(&store(&d).adopt().unwrap())), (of(&[("A", 40)]), of(&[("A", 40)])));
}

/// Taken over twice, with a line cut off at the end, or with a clock that ran backwards: the same list.
#[test]
fn reading_twice_a_torn_line_and_a_wrong_clock_change_nothing() {
    let list = |clock: i64, torn: bool, twice: bool| {
        let d = TestDir::new("media-same");
        let mut session = store(&d).begin(|| false).unwrap();
        for (i, (rel, pos)) in [("A", 500), ("B", 5), ("A", 100)].into_iter().enumerate() {
            session.store(Note { at: 1_798_290_000 + clock * i as i64, ..note(rel, pos) }, Why::Tick, Instant::now()).unwrap();
        }
        if twice {
            store(&d).adopt().unwrap();
        }
        session.finish(Instant::now());
        if torn {
            let file = d.join("media/journal/e1-s1/000.log");
            let mut bytes = std::fs::read(&file).unwrap();
            let line = bytes.split_inclusive(|b| *b == b'\n').next_back().unwrap().to_vec();
            // A newer line, but not whole; and one that is whole and says something else than its checksum.
            bytes.extend_from_slice(&line[..line.len() / 2]);
            bytes.push(b'\n');
            let mut wrong = line.clone();
            let at = wrong.windows(3).position(|w| w == b"100").unwrap();
            wrong[at] = b'9';
            bytes.extend_from_slice(&wrong);
            bytes.extend_from_slice(&line[..line.len() - 9]);
            std::fs::write(&file, bytes).unwrap();
        }
        store(&d).adopt().unwrap();
        let first = std::fs::read(d.join(FILE)).unwrap();
        store(&d).adopt().unwrap();
        assert_eq!(std::fs::read(d.join(FILE)).unwrap(), first);
        let mut items = store(&d).look().unwrap().items;
        items.iter_mut().for_each(|i| i.at = 0);
        items
    };
    let want = list(1, false, false);
    assert_eq!(want.iter().map(|i| i.pos_ms).collect::<Vec<_>>(), [100, 5]);
    for (clock, torn, twice) in [(-3600, false, false), (1, true, false), (1, false, true), (-1, true, true)] {
        assert_eq!(list(clock, torn, twice), want, "clock {clock}, torn {torn}, twice {twice}");
    }
}

/// List and copy both damaged: they stay as files of their own, the journals still count, numbers go on.
#[test]
fn two_damaged_lists_are_kept_and_the_journals_count() {
    let d = TestDir::new("media-damaged");
    play(&d, &[("A", 1)]);
    store(&d).adopt().unwrap();
    for round in 0..2 {
        let number = play(&d, &[("B", 2 + round)]);
        let (one, two) = (format!("not json {round}"), format!("{{\"schema\":1,\"round\":{round}"));
        std::fs::write(d.join(FILE), &one).unwrap();
        std::fs::write(d.join(BAK), &two).unwrap();
        assert_eq!(seen(&d), of(&[("B", 2 + round)]));
        assert_eq!(places(&store(&d).adopt().unwrap()), of(&[("B", 2 + round)]));
        assert_eq!(DAMAGED.map(|n| std::fs::read_to_string(d.join(n)).unwrap()), [one, two], "round {round}");
        assert_eq!(play(&d, &[]), number + 1);
        store(&d).adopt().unwrap();
    }
    // One of them is enough, whichever it is.
    for bad in [FILE, BAK] {
        std::fs::write(d.join(bad), "\0\0\0").unwrap();
        assert_eq!(seen(&d), of(&[("B", 3)]), "{bad}");
        play(&d, &[("C", 1)]);
        store(&d).adopt().unwrap();
        assert_eq!(std::fs::read(d.join(FILE)).unwrap(), std::fs::read(d.join(BAK)).unwrap());
        store(&d).forget(&[film("C").key()]).unwrap();
    }
}

/// Two cards with the same series: settings of their own.
#[test]
fn a_series_is_remembered_per_card() {
    let d = TestDir::new("media-series");
    let series = |root: &str, look: &str| Series { kind: Kind::Video, root: root.into(), rel: "Show".into(), look: look.into(), audio: "ja".into(), sub: String::new() };
    store(&d).set_series(series("vfat-1", "crt")).unwrap();
    store(&d).set_series(series("vfat-2", "whole")).unwrap();
    store(&d).set_series(series("vfat-1", "tv43")).unwrap();
    assert_eq!(store(&d).look().unwrap().series, [series("vfat-2", "whole"), series("vfat-1", "tv43")]);
}

/// The player writes one more line and ends, exactly between the two steps of whoever takes its journal over.
#[test]
fn a_line_written_while_the_journal_is_taken_over_is_not_lost() {
    let d = TestDir::new("media-race");
    let mut session = store(&d).begin(|| false).unwrap();
    session.store(note("A", 1), Why::Tick, Instant::now()).unwrap();
    MEANWHILE.set(Some(Box::new(move || {
        session.store(note("A", 2), Why::Tick, Instant::now()).unwrap();
        session.store(note("B", 3), Why::End, Instant::now()).unwrap();
        session.finish(Instant::now());
    })));
    store(&d).adopt().unwrap();
    assert_eq!(seen(&d), of(&[("A", 2), ("B", 3)]));
    store(&d).adopt().unwrap();
    assert_eq!((seen(&d), segments(&d)), (of(&[("A", 2), ("B", 3)]), 0));
}

/// The card refuses an entry of A, the player goes on to B, the card recovers: both are on it, in a new segment, and the one
/// with the error was never written again.
#[test]
fn an_error_costs_no_place_and_its_segment_is_left_alone() {
    let faults: [(&str, Op, fn() -> Fault); 4] = [
        ("short", Op::Write, || Fault::Short(40)),
        ("full", Op::Write, || Fault::Errno(libc::ENOSPC)),
        ("EIO on write", Op::Write, || Fault::Errno(libc::EIO)),
        ("EIO on sync", Op::SyncFile, || Fault::Errno(libc::EIO)),
    ];
    for (what, at, fault) in faults {
        let d = TestDir::new("media-error");
        play(&d, &[("Z", 9)]);
        store(&d).adopt().unwrap();
        sim::insert(&d, |_| ());
        let t = Instant::now();
        let after = |s: u64| t + Duration::from_secs(s);
        let mut session = store(&d).begin(|| false).unwrap();
        assert!(session.store(note("A", 1), Why::Tick, t).unwrap().durable, "{what}");
        sim::with(|c| c.rule = Some(Box::new(move |op, name| (op == at && name.ends_with(".log")).then(fault))));
        assert!(!session.store(note("A", 2), Why::Tick, after(1)).unwrap().durable, "{what}");
        let file = d.join("media/journal/e1-s2/000.log");
        let bytes = std::fs::read(&file).unwrap();
        assert!(!session.store(note("A", 3), Why::Switch, after(2)).unwrap().durable, "{what}");
        assert!(!session.store(note("B", 4), Why::Tick, after(3)).unwrap().durable, "{what}");
        session.tick(after(12));
        assert_eq!((session.in_trouble(after(20)), session.in_trouble(after(1) + TELL_AFTER)), (false, true), "{what}");
        sim::with(|c| c.rule = None);
        session.tick(after(13));
        assert!(session.in_trouble(after(21)), "{what}: not tried again before its time");
        session.tick(after(12) + RETRY);
        assert!(!session.in_trouble(after(60)), "{what}");
        assert!(session.store(note("B", 5), Why::Tick, after(61)).unwrap().durable, "{what}");
        assert_eq!(std::fs::read(&file).unwrap(), bytes, "{what}: the segment with the error was written again");
        let left = TestDir::new("media-error-left");
        sim::eject().after(Loss::All, &left);
        assert_eq!(seen(&left), of(&[("A", 3), ("B", 5), ("Z", 9)]), "{what}");
    }
}

/// While the card refuses, the newest entry of each of the last 64 titles is kept; and a path too long is refused at once.
#[test]
fn what_waits_in_memory_is_limited() {
    let d = TestDir::new("media-wait");
    sim::insert(&d, |_| ());
    let mut session = store(&d).begin(|| false).unwrap();
    sim::with(|c| c.rule = Some(Box::new(|op, _| (op == Op::Write).then_some(Fault::Errno(libc::ENOSPC)))));
    let t = Instant::now();
    for i in 0..100 {
        session.store(note(&format!("{i:03}"), i), Why::Tick, t).unwrap();
        session.store(note(&format!("{i:03}"), i + 1), Why::Tick, t).unwrap();
    }
    sim::with(|c| c.rule = None);
    assert!(session.finish(t));
    sim::eject();
    let got = seen(&d);
    assert_eq!((got.len(), got["036"], got["099"], got.get("035")), (64, 37, 100, None));
    let mut session = store(&d).begin(|| false).unwrap();
    assert!(session.store(note(&"x".repeat(5000), 1), Why::Tick, t).is_err());
    assert_eq!(session.store(note("ok", 1), Why::Tick, t).unwrap().n, 1, "it took no number");
}

/// Clear and restore while something plays: refused, and nothing changed; or done once the player has quit.
#[test]
fn a_clear_waits_for_the_player_or_changes_nothing() {
    let d = TestDir::new("media-clear");
    play(&d, &[("A", 1)]);
    store(&d).adopt().unwrap();
    play(&d, &[("A", 2)]);
    let mut session = store(&d).begin(|| false).unwrap();
    session.store(note("B", 3), Why::Tick, Instant::now()).unwrap();
    let number = session.number();
    let before = tree(&d);
    assert!(matches!(store(&d).stopped(|| ()), Err(Trouble::Playing)));
    assert_eq!(tree(&d), before);
    let old = TestDir::new("media-clear-old");
    let mut running = Some(session);
    let stopped = store(&d).stopped(|| {
        running.take().unwrap().finish(Instant::now());
        sim::copy_tree(&d.join("media/journal"), &old);
    });
    stopped.unwrap().clear().unwrap();
    assert!(seen(&d).is_empty() && segments(&d) == 0);

    // Old journals turn up again, one with a session number far above: their epoch is over.
    sim::copy_tree(&old, &d.join("media/journal"));
    std::fs::rename(d.join("media/journal/e1-s2"), d.join("media/journal/e1-s900")).unwrap();
    assert!(seen(&d).is_empty());
    assert!(store(&d).adopt().unwrap().items.is_empty() && seen(&d).is_empty());
    assert!(play(&d, &[("C", 5)]) > number.max(900), "numbers only rise");
    // Neither file alone brings anything back.
    for bad in [FILE, BAK] {
        std::fs::write(d.join(bad), "damaged").unwrap();
        assert_eq!(seen(&d), of(&[("C", 5)]), "{bad}");
        store(&d).adopt().unwrap();
    }
}

/// A backup brings titles, never numbers or an epoch: every later session wins, and nothing is given out twice.
#[test]
fn a_restore_takes_titles_and_no_numbers() {
    let d = TestDir::new("media-restore");
    play(&d, &[("A", 1), ("B", 1)]);
    store(&d).adopt().unwrap();
    let backup = std::fs::read_to_string(d.join(FILE)).unwrap().replace("\"next_s\":2", "\"next_s\":1").replace("\"s\":1,", "\"s\":99999,");
    assert!(backup.contains("99999"));
    let number = play(&d, &[("A", 2), ("C", 2)]);
    let mut stopped = store(&d).stopped(|| ()).unwrap();
    stopped.adopt().unwrap();
    stopped.restore(FromBackup::read(backup.into_bytes()).unwrap()).unwrap();
    assert_eq!(seen(&d), of(&[("A", 1), ("B", 1)]));
    assert_eq!(play(&d, &[("A", 0)]), number + 1);
    assert_eq!(places(&store(&d).adopt().unwrap()), of(&[("A", 0), ("B", 1)]));
    assert!(FromBackup::read(b"{}".to_vec()).is_none() && FromBackup::read(br#"{"schema":2}"#.to_vec()).is_none());
}

/// 5000 titles in the list and one more, whose session is over: it is shown, its segment, folder and number stay through
/// any number of runs, and titles in the list go on being updated. With room for it, it moves into the list, and only then
/// the segment goes. The title taken out for that doesn't come back from that segment.
#[test]
fn a_full_list_pushes_nothing_out_and_loses_nothing() {
    let d = TestDir::new("media-full");
    store(&d).stopped(|| ()).unwrap().restore(full_list()).unwrap();
    let number = play(&d, &[("Old/7.mkv", 700), ("New", 5)]);
    let mut session = store(&d).begin(|| false).unwrap();
    session.store(note("Old/8.mkv", 800), Why::Tick, Instant::now()).unwrap();
    for run in 0..3 {
        let view = if run == 1 { store(&d).look().unwrap() } else { store(&d).adopt().unwrap() };
        assert!(view.full && view.items.len() == MAX_ITEMS + 1, "run {run}");
        let got = places(&view);
        assert_eq!((got["Old/7.mkv"], got["Old/8.mkv"], got["New"], got["Old/0.mkv"]), (700, 800, 5, 1), "run {run}");
        assert!(d.join(format!("media/journal/e2-s{number}/000.log")).exists(), "run {run}");
    }
    let list = Doc::parse(std::fs::read(d.join(FILE)).unwrap());
    assert_eq!((list.list().unwrap().items.len(), list.list().unwrap().items.contains_key(&film("New").key())), (MAX_ITEMS, false));
    session.finish(Instant::now());
    let view = store(&d).forget(&[film("Old/7.mkv").key()]).unwrap();
    assert!(!view.full);
    for _ in 0..2 {
        let got = places(&store(&d).adopt().unwrap());
        assert_eq!((got.len(), got.get("Old/7.mkv"), got["New"], got["Old/8.mkv"]), (MAX_ITEMS, None, 5, 800));
        assert_eq!(segments(&d), 0);
    }
    assert!(play(&d, &[("Old/7.mkv", 1)]) > number);
    assert_eq!(seen(&d)["Old/7.mkv"], 1, "played again, it is back");
}

/// A title taken out while its entries have to stay in a journal stays out.
#[test]
fn a_title_taken_out_stays_out_while_its_journal_is_there() {
    let d = TestDir::new("media-forget");
    let mut session = store(&d).begin(|| false).unwrap();
    session.store(note("A", 1), Why::Tick, Instant::now()).unwrap();
    session.store(note("B", 2), Why::Tick, Instant::now()).unwrap();
    store(&d).adopt().unwrap();
    assert_eq!(places(&store(&d).forget(&[film("A").key()]).unwrap()), of(&[("B", 2)]));
    assert_eq!((seen(&d), places(&store(&d).adopt().unwrap())), (of(&[("B", 2)]), of(&[("B", 2)])));
    session.store(note("B", 3), Why::Tick, Instant::now()).unwrap();
    assert_eq!(seen(&d), of(&[("B", 3)]));
    session.store(note("A", 4), Why::Tick, Instant::now()).unwrap();
    session.finish(Instant::now());
    assert_eq!(places(&store(&d).adopt().unwrap()), of(&[("A", 4), ("B", 3)]));
    store(&d).adopt().unwrap();
    assert!(!std::fs::read_to_string(d.join(FILE)).unwrap().contains("gone"));
}

/// "Continue at 12:31?" — yes: the place moves to the file as it is now, once, and the next time nobody asks.
#[test]
fn a_moved_film_takes_its_place_along() {
    use super::super::identity::{resume, Resume};
    let d = TestDir::new("media-same-film");
    play(&d, &[("Old name", 751_000)]);
    let now = Media { mtime: 5, ..film("New name") };
    let ask = |view: &View| resume(&now, view.items.iter().map(|i| (&i.media, i.number())));
    assert_eq!(ask(&store(&d).look().unwrap()), Resume::Ask(0));
    let view = store(&d).same_film(&film("Old name").key(), &now).unwrap();
    assert_eq!((places(&view), ask(&view)), (of(&[("New name", 751_000)]), Resume::Continue(0)));
    assert_eq!(ask(&store(&d).adopt().unwrap()), Resume::Continue(0));
}

/// An album is one line, with the track that played last.
#[test]
fn music_has_one_place_per_album() {
    let d = TestDir::new("media-album");
    let mut session = store(&d).begin(|| false).unwrap();
    for (rel, pos) in [("Album/01.flac", 1), ("Album/02.flac", 2), ("Other/01.flac", 3)] {
        let item = Media { kind: Kind::Music, mark: rel.into(), ..film(rel) };
        session.store(Note { item, ..note(rel, pos) }, Why::Tick, Instant::now()).unwrap();
    }
    session.finish(Instant::now());
    assert_eq!(places(&store(&d).adopt().unwrap()), of(&[("Album/02.flac", 2), ("Other/01.flac", 3)]));
}

/// A title without room in the list. Its newer entry went into a new segment whose sync failed: readable, and in memory
/// only. The segment with the older entry stays, though its successor's first line can be read. Once a newer entry is
/// proven, it may go.
#[test]
fn a_readable_successor_is_no_proof() {
    let d = TestDir::new("media-proof");
    store(&d).stopped(|| ()).unwrap().restore(full_list()).unwrap();
    sim::insert(&d, |_| ());
    let t = Instant::now();
    let mut session = store(&d).begin(|| false).unwrap();
    session.segment = 1;
    assert!(session.store(note("New", 1), Why::Tick, t).unwrap().durable);
    sim::with(|c| c.rule = Some(Box::new(|op, name| (op == Op::SyncFile && name == "001.log").then_some(Fault::Errno(libc::EIO)))));
    assert!(!session.store(note("New", 2), Why::Tick, t).unwrap().durable);
    sim::with(|c| c.rule = None);
    let old = d.join("media/journal/e2-s1/000.log");
    let next = std::fs::read_to_string(d.join("media/journal/e2-s1/001.log")).unwrap();
    assert!(next.contains("prev_sha256") && next.contains("\"pos_ms\":2"), "the successor and the newer entry can be read");
    assert_eq!(places(&store(&d).adopt().unwrap())["New"], 2);
    assert!(old.exists(), "deleted for an entry that is in memory only");
    let left = TestDir::new("media-proof-left");
    sim::with(|c| c.after(Loss::All, &left));
    assert_eq!(seen(&left)["New"], 1);

    // Tried again: the new segment says its predecessor is torn, and what it proves doesn't reach back over that.
    session.tick(t + RETRY);
    let third = std::fs::read_to_string(d.join("media/journal/e2-s1/002.log")).unwrap();
    assert!(third.contains("\"torn\":1") && third.contains("\"pos_ms\":2"));
    store(&d).adopt().unwrap();
    assert!(old.exists(), "nothing says yet that the third segment was synced");
    assert!(session.store(note("New", 3), Why::Tick, t + RETRY).unwrap().durable);
    store(&d).adopt().unwrap();
    assert!(!old.exists(), "proven by the successor of the third: entry 2");
    assert!(d.join("media/journal/e2-s1/001.log").exists(), "torn, so its end isn't known while the session runs");
    let left = TestDir::new("media-proof-left2");
    sim::eject().after(Loss::All, &left);
    assert_eq!(seen(&left)["New"], 3);
}

/// Taking over, cut at every step: no place is ever missing or older, and the two files end up the same.
#[test]
fn a_cut_while_taking_over_loses_nothing() {
    for fat in [false, true] {
        let start = TestDir::new("media-adopt");
        play(&start, &[("A", 1), ("B", 1)]);
        store(&start).adopt().unwrap();
        play(&start, &[("A", 2), ("C", 1)]);
        play(&start, &[("C", 2)]);
        let want = of(&[("A", 2), ("B", 1), ("C", 2)]);
        sim::every_cut(
            &start,
            insert_plain(fat),
            |data| drop(store(data).adopt()),
            |left, cut, loss| {
                let what = format!("fat {fat}, step {cut:?}, {loss:?}");
                assert_eq!(seen(left), want, "{what}");
                assert_eq!(places(&store(left).adopt().unwrap()), want, "{what}");
                assert_eq!((seen(left), segments(left)), (want.clone(), 0), "{what}");
                assert_eq!(std::fs::read(left.join(FILE)).unwrap(), std::fs::read(left.join(BAK)).unwrap(), "{what}");
                // The list alone is enough now, from either file.
                std::fs::write(left.join(FILE), "damaged").unwrap();
                assert_eq!(seen(left), want, "{what}");
            },
        );
    }
}

/// A number is given out once, wherever the power goes.
#[test]
fn a_session_number_is_never_given_out_twice() {
    for fat in [false, true] {
        let start = TestDir::new("media-number");
        let given = RefCell::new(0);
        let act = |data: &Path| {
            given.replace(0);
            for _ in 0..2 {
                if let Ok(s) = store(data).begin(|| false) {
                    given.replace(s.number());
                }
            }
        };
        sim::every_cut(&start, insert_plain(fat), act, |left, cut, loss| {
            let what = format!("fat {fat}, step {cut:?}, {loss:?}");
            let next = store(left).begin(|| false).unwrap_or_else(|e| panic!("{what}: {e:?}"));
            assert!(next.number() > *given.borrow(), "{what}: {} after {}", next.number(), given.borrow());
        });
    }
}

/// Clearing and restoring, cut at every step, with a whole list, and with either file damaged before. What is left is all of
/// the old or all of the new; the new for certain once it was reported; and nothing cleared ever comes back by itself, also
/// when a file is damaged later. Where it can't be told, nothing is touched until the player chose.
#[test]
fn a_cut_while_clearing_or_restoring_leaves_the_old_or_the_new() {
    let mut unclear = 0;
    for (fat, restore, damaged) in [(false, false, None), (true, false, None), (true, true, None), (false, true, Some(FILE)), (false, false, Some(BAK))] {
        let start = TestDir::new("media-switch");
        play(&start, &[("A", 1), ("B", 1)]);
        store(&start).adopt().unwrap();
        play(&start, &[("A", 2)]);
        if let Some(file) = damaged {
            std::fs::write(start.join(file), "damaged").unwrap();
        }
        let old = of(&[("A", 2), ("B", 1)]);
        let new = if restore { of(&[("R", 7)]) } else { BTreeMap::new() };
        let done = RefCell::new(false);
        let act = |data: &Path| {
            let change = || -> Result<(), Trouble> {
                let mut stopped = store(data).stopped(|| ())?;
                if !restore {
                    return stopped.clear();
                }
                stopped.adopt()?;
                let r = Item { media: film("R"), pos_ms: 7, dur_ms: 9, done: false, s: 500, n: 1, at: 3, audio: String::new(), sub: String::new() };
                stopped.restore(FromBackup(List { items: [(r.media.key(), r)].into(), ..List::default() }))
            };
            done.replace(change().is_ok());
        };
        sim::every_cut(&start, insert_plain(fat), act, |left, cut, loss| {
            let what = format!("fat {fat}, restore {restore}, damaged {damaged:?}, step {cut:?}, {loss:?}");
            assert!(cut.is_some() || *done.borrow(), "{what}");
            let before = tree(left);
            match store(left).look() {
                Ok(view) => {
                    let got = places(&view);
                    assert!(got == new || got == old && !*done.borrow(), "{what}: {got:?}");
                    // Whoever comes next finishes it, and it stays that way whatever breaks after.
                    assert_eq!(places(&store(left).adopt().unwrap()), got, "{what}");
                    assert!(!left.join(NEXT).exists(), "{what}");
                    for bad in [FILE, BAK] {
                        let good = std::fs::read(left.join(bad)).unwrap();
                        std::fs::write(left.join(bad), "damaged").unwrap();
                        assert_eq!(seen(left), got, "{what}: then {bad} damaged");
                        std::fs::write(left.join(bad), good).unwrap();
                    }
                    assert!(store(left).begin(|| false).unwrap().number() > 2, "{what}");
                }
                Err(Trouble::Unclear(why, copies)) => {
                    unclear += 1;
                    assert_eq!(why, Unclear::Interrupted, "{what}");
                    assert!(!*done.borrow() && copies.iter().any(|(c, _)| *c == Copy::Next), "{what}");
                    assert!(store(left).adopt().is_err() && store(left).begin(|| false).is_err(), "{what}");
                    assert_eq!(tree(left), before, "{what}: something was touched");
                }
                Err(e) => panic!("{what}: {e:?}"),
            }
        });
    }
    println!("{unclear} cuts left an unclear state");
}

/// Cleared, or restored: the first place of the floor has the new epoch, the second not yet, the power goes, and then the
/// first is damaged. The old epoch is all the floor can say, and a new list says otherwise. That is not for the program to
/// decide: both places, the new list and everything else stay as they are, before any repair, until the player chose.
#[test]
fn a_damaged_floor_with_a_newer_list_beside_it_is_asked_about() {
    for restore in [false, true] {
        let start = TestDir::new("media-between");
        play(&start, &[("A", 1)]);
        store(&start).adopt().unwrap();
        let number = play(&start, &[("A", 2)]);
        let bytes = std::fs::read(start.join(FILE)).unwrap();
        // The second place refuses its new epoch.
        let writes = Rc::new(RefCell::new(0));
        let count = writes.clone();
        sim::insert(&start, |c| {
            c.rule = Some(Box::new(move |op, name| {
                let next_is_there = *count.borrow() > 0 || (op == Op::Name && name == NEXT);
                if op == Op::Name && name == NEXT {
                    *count.borrow_mut() += 1;
                }
                if next_is_there && op == Op::Write && name.starts_with("floor") {
                    *count.borrow_mut() += 1;
                    // The writer confirmed the floor before; this is the switch, first place, then second.
                    return (*count.borrow() > 2).then_some(Fault::Errno(libc::EIO));
                }
                None
            }))
        });
        let mut stopped = store(&start).stopped(|| ()).unwrap();
        let done = if restore {
            stopped.adopt().unwrap();
            stopped.restore(FromBackup::read(bytes).unwrap())
        } else {
            stopped.clear()
        };
        assert!(matches!(done, Err(Trouble::Unfinished(_))), "{done:?}");
        let left = TestDir::new("media-between-left");
        sim::eject().after(Loss::All, &left);
        let floors = FLOOR.map(|n| std::fs::read(left.join("media").join(n)).unwrap());
        let newer = floors.iter().position(|f| String::from_utf8_lossy(f).contains("\"min_epoch\":2")).expect("the first place has it");
        assert!(!String::from_utf8_lossy(&floors[1 - newer]).contains("\"min_epoch\":2"));

        // Undamaged, the next one who comes finishes it.
        let whole = TestDir::new("media-between-whole");
        sim::copy_tree(&left, &whole);
        store(&whole).adopt().unwrap();
        assert_eq!(seen(&whole), if restore { of(&[("A", 1)]) } else { BTreeMap::new() });

        let path = left.join("media").join(FLOOR[newer]);
        let untouched = |what: &str, why: Unclear| {
            let before = tree(&left);
            for result in [store(&left).look().map(|_| ()), store(&left).adopt().map(|_| ()), store(&left).begin(|| false).map(|_| ()), store(&left).stopped(|| ()).unwrap().clear()] {
                assert!(matches!(&result, Err(Trouble::Unclear(w, _)) if *w == why), "restore {restore}, {what}: {result:?}");
            }
            assert_eq!(tree(&left), before, "restore {restore}, {what}: something was touched");
        };
        let mut broken = floors[newer].clone();
        broken[80] ^= 1;
        // Emptied, cut off, all zeros, one bit: damaged each time, also where nothing but zeros is left.
        for (what, bytes) in [("empty", vec![]), ("a few zeros", vec![0; 100]), ("one zero short", vec![0; FLOOR_SIZE - 1]), ("all zeros", vec![0; FLOOR_SIZE]), ("one bit", broken)] {
            std::fs::write(&path, &bytes).unwrap();
            untouched(what, Unclear::Interrupted);
            // The card fails to read the new list: that is no reason to take it for a damaged one and go on without it.
            sim::insert(&left, |c| c.unreadable.extend([NEXT.to_string()]));
            untouched(what, Unclear::Unreadable);
            sim::eject();
        }

        for (how, want) in [(Repair::Fresh, BTreeMap::new()), (Repair::Use(Copy::Main), of(&[("A", 2)])), (Repair::Use(Copy::Next), if restore { of(&[("A", 1)]) } else { BTreeMap::new() })] {
            let chosen = TestDir::new("media-between-chosen");
            sim::copy_tree(&left, &chosen);
            store(&chosen).stopped(|| ()).unwrap().repair(how).unwrap();
            assert_eq!(seen(&chosen), want, "{how:?}");
            assert_eq!((places(&store(&chosen).adopt().unwrap()), chosen.join(NEXT).exists()), (want, false), "{how:?}");
            assert!(play(&chosen, &[]) > number, "{how:?}");
        }
    }
}

/// The other unclear states: nothing is written, given out or deleted.
#[test]
fn an_unclear_state_is_left_as_it_is() {
    let base = TestDir::new("media-unclear");
    play(&base, &[("A", 1)]);
    store(&base).adopt().unwrap();
    play(&base, &[("B", 2)]);
    let floor = |d: &Path, n: usize| d.join("media").join(FLOOR[n]);
    type Harm<'a> = (&'a str, Unclear, Box<dyn Fn(&Path) + 'a>);
    let harms: Vec<Harm> = vec![
        ("floor gone", Unclear::Floor, Box::new(|d| (0..2).for_each(|n| std::fs::remove_file(floor(d, n)).unwrap()))),
        ("floor empty", Unclear::Floor, Box::new(|d| (0..2).for_each(|n| std::fs::write(floor(d, n), [0; FLOOR_SIZE]).unwrap()))),
        ("floor damaged", Unclear::Floor, Box::new(|d| (0..2).for_each(|n| std::fs::write(floor(d, n), "x").unwrap()))),
        ("media folder gone", Unclear::Floor, Box::new(|d| std::fs::remove_dir_all(d.join("media")).unwrap())),
        ("list ahead", Unclear::Ahead, Box::new(|d| {
            let text = std::fs::read_to_string(d.join(FILE)).unwrap();
            std::fs::write(d.join(BAK), text.replace("\"epoch\":1", "\"epoch\":5")).unwrap();
        })),
        ("journal ahead", Unclear::Ahead, Box::new(|d| std::fs::rename(d.join("media/journal/e1-s2"), d.join("media/journal/e3-s2")).unwrap())),
        ("only older lists", Unclear::OnlyOlder, Box::new(|d| {
            let text = std::fs::read_to_string(d.join(FILE)).unwrap();
            store(d).stopped(|| ()).unwrap().clear().unwrap();
            std::fs::write(d.join(FILE), &text).unwrap();
            std::fs::write(d.join(BAK), &text).unwrap();
        })),
    ];
    for (what, why, harm) in harms {
        let d = TestDir::new("media-unclear-case");
        sim::copy_tree(&base, &d);
        harm(&d);
        let before = tree(&d);
        for result in [store(&d).look().map(|_| ()), store(&d).adopt().map(|_| ()), store(&d).begin(|| false).map(|_| ()), store(&d).stopped(|| ()).unwrap().clear()] {
            assert!(matches!(&result, Err(Trouble::Unclear(w, _)) if *w == why), "{what}: {result:?}");
        }
        assert_eq!(tree(&d), before, "{what}: something was touched");
        store(&d).stopped(|| ()).unwrap().repair(Repair::Use(Copy::Main)).unwrap();
        assert_eq!(seen(&d)["A"], 1, "{what}");
        assert!(play(&d, &[("A", 9)]) > 2 || what == "media folder gone", "{what}");
        assert_eq!(places(&store(&d).adopt().unwrap())["A"], 9, "{what}");
    }
}

/// The card fails to read a list for a while. With the other one there, that one counts. With neither, nothing is written
/// and nothing moved aside, and once the card answers everything is there.
#[test]
fn a_list_the_card_fails_to_read_is_no_damaged_one() {
    let d = TestDir::new("media-unread");
    play(&d, &[("A", 1)]);
    store(&d).adopt().unwrap();
    play(&d, &[("B", 2)]);
    let before = tree(&d);
    sim::insert(&d, |c| c.unreadable.extend([FILE.to_string(), BAK.to_string()]));
    for result in [store(&d).look().map(|_| ()), store(&d).adopt().map(|_| ()), store(&d).begin(|| false).map(|_| ()), store(&d).stopped(|| ()).unwrap().clear()] {
        assert!(matches!(result, Err(Trouble::Unclear(Unclear::Unreadable, _))), "{result:?}");
    }
    assert_eq!(tree(&d), before);
    for bad in [FILE, BAK] {
        sim::with(|c| c.unreadable = [bad.to_string()].into());
        assert_eq!(places(&store(&d).adopt().unwrap()), of(&[("A", 1), ("B", 2)]), "{bad}");
    }
    sim::eject();
    assert_eq!(seen(&d), of(&[("A", 1), ("B", 2)]));
}

/// A place that is only in a journal, because the list is full or the journal can't be read, would be lost with a restore or
/// with the choice of a copy: refused, and nothing changed. Clearing is meant to lose it.
#[test]
fn a_restore_that_would_lose_a_place_is_refused() {
    let refused = |d: &Path, what: &str, why: fn(&Trouble) -> bool| {
        let before = tree(d);
        let mut stopped = store(d).stopped(|| ()).unwrap();
        assert!(why(&stopped.adopt().unwrap_err()), "{what}: taken over");
        assert!(why(&stopped.restore(FromBackup(List::default())).unwrap_err()), "{what}: restored all the same");
        assert!(tree(d) == before, "{what}: something was touched");
        // The same with a copy the player chose, in an unclear state.
        let floors = FLOOR.map(|n| d.join("media").join(n));
        floors.iter().for_each(|f| std::fs::write(f, "x").unwrap());
        assert!(why(&store(d).stopped(|| ()).unwrap().repair(Repair::Use(Copy::Main)).unwrap_err()), "{what}: repaired");
        floors.iter().for_each(|f| std::fs::write(f, &before[f.strip_prefix(d).unwrap()]).unwrap());
        assert!(tree(d) == before, "{what}: something was touched by the repair");
    };
    let d = TestDir::new("media-refuse-full");
    store(&d).stopped(|| ()).unwrap().restore(full_list()).unwrap();
    play(&d, &[("New", 5)]);
    refused(&d, "full", |e| matches!(e, Trouble::Full));
    assert_eq!((seen(&d).len(), seen(&d)["New"]), (MAX_ITEMS + 1, 5));
    let cleared = TestDir::new("media-refuse-clear");
    sim::copy_tree(&d, &cleared);
    store(&cleared).stopped(|| ()).unwrap().clear().unwrap();
    assert!(seen(&cleared).is_empty());
    // With room for it, it is in the list, and so in the backup made before.
    store(&d).forget(&[film("Old/7.mkv").key()]).unwrap();
    let mut stopped = store(&d).stopped(|| ()).unwrap();
    stopped.adopt().unwrap();
    assert!(std::fs::read_to_string(d.join(FILE)).unwrap().contains("\"New\""));
    stopped.restore(FromBackup(List::default())).unwrap();
    assert!(seen(&d).is_empty());

    let d = TestDir::new("media-refuse-unread");
    play(&d, &[("A", 1)]);
    store(&d).adopt().unwrap();
    play(&d, &[("B", 2)]);
    sim::insert(&d, |c| c.unreadable.extend(["000.log".to_string()]));
    refused(&d, "unread", |e| matches!(e, Trouble::Card(_)));
    sim::eject();
    assert_eq!(seen(&d), of(&[("A", 1), ("B", 2)]));
    FLOOR.iter().for_each(|n| std::fs::write(d.join("media").join(n), "x").unwrap());
    store(&d).stopped(|| ()).unwrap().repair(Repair::Use(Copy::Main)).unwrap();
    assert_eq!(seen(&d), of(&[("A", 1), ("B", 2)]), "read again, it comes along");
}

/// A restore was let in and then stopped, so only the new list has the places. The next thing is a clear, with nobody taking
/// over in between, and it fails at the floor, or the power goes at any of its steps. The restored places are there, or the
/// clear is through; and each file alone is enough.
#[test]
fn a_clear_after_an_unfinished_restore_keeps_what_was_restored() {
    for fat in [false, true] {
        let d = TestDir::new("media-reuse");
        play(&d, &[("A", 1)]);
        store(&d).adopt().unwrap();
        let mut stopped = store(&d).stopped(|| ()).unwrap();
        stopped.adopt().unwrap();
        let after_next = |hit: fn(Op, &str) -> bool| {
            let mut next = false;
            move |op: Op, name: &str| {
                next |= op == Op::Name && name == "media_progress.next.json.new";
                (next && hit(op, name)).then_some(Fault::Errno(libc::EIO))
            }
        };
        sim::insert(&d, |c| {
            c.fat = fat;
            c.rule = Some(Box::new(after_next(|op, name| op == Op::Name && name == "media_progress.json.new")));
        });
        let r = Item { media: film("R"), pos_ms: 7, dur_ms: 9, done: false, s: 500, n: 1, at: 3, audio: String::new(), sub: String::new() };
        let done = stopped.restore(FromBackup(List { items: [(r.media.key(), r)].into(), ..List::default() }));
        assert!(matches!(done, Err(Trouble::Unfinished(_))), "{done:?}");
        let start = TestDir::new("media-reuse-start");
        sim::eject().after(Loss::All, &start);
        let restored = of(&[("R", 7)]);
        assert_eq!((seen(&start), start.join(NEXT).exists()), (restored.clone(), true));

        let failed = TestDir::new("media-reuse-failed");
        sim::copy_tree(&start, &failed);
        sim::insert(&failed, |c| {
            c.fat = fat;
            c.rule = Some(Box::new(after_next(|op, name| op == Op::Write && name.starts_with("floor"))));
        });
        let done = store(&failed).stopped(|| ()).unwrap().clear();
        assert!(matches!(done, Err(Trouble::Card(_))), "{done:?}");
        let left = TestDir::new("media-reuse-left");
        sim::eject().after(Loss::All, &left);
        for d in [&failed, &left] {
            assert_eq!(seen(d), restored, "fat {fat}: the clear failed, and took the restored places along");
            for bad in [FILE, BAK] {
                let good = std::fs::read(d.join(bad)).unwrap();
                std::fs::write(d.join(bad), "damaged").unwrap();
                assert_eq!(seen(d), restored, "fat {fat}: {bad} damaged");
                std::fs::write(d.join(bad), good).unwrap();
            }
            assert_eq!(places(&store(d).adopt().unwrap()), restored);
        }

        let clear = |data: &Path| drop(store(data).stopped(|| ()).and_then(|s| s.clear()));
        sim::every_cut(&start, insert_plain(fat), clear, |left, cut, loss| match store(left).look() {
            Ok(view) => assert!(view.items.is_empty() || cut.is_some() && places(&view) == restored, "fat {fat}, step {cut:?}, {loss:?}: {:?}", places(&view)),
            Err(Trouble::Unclear(Unclear::Interrupted, copies)) => {
                assert!(cut.is_some() && copies.iter().any(|(c, _)| *c == Copy::Main), "fat {fat}, step {cut:?}, {loss:?}: {copies:?}");
                store(left).stopped(|| ()).unwrap().repair(Repair::Use(Copy::Main)).unwrap();
                assert_eq!(seen(left), restored);
            }
            Err(e) => panic!("fat {fat}, step {cut:?}, {loss:?}: {e:?}"),
        });
    }
}

/// Two titles without room in the list, each in a segment of its own. One is taken out and its segment deleted, the other
/// segment stays. A later run of the store, then a power cut: the title stays out, also when the card failed to confirm the
/// deletion and a later sync says nothing of that.
#[test]
fn a_title_taken_out_does_not_come_back_with_a_power_cut() {
    for fault in [false, true] {
        let d = TestDir::new("media-sweep");
        store(&d).stopped(|| ()).unwrap().restore(full_list()).unwrap();
        let mut session = store(&d).begin(|| false).unwrap();
        session.segment = 1;
        for rel in ["New A", "New B"] {
            assert!(session.store(note(rel, 5), Why::Switch, Instant::now()).unwrap().durable);
        }
        assert!(session.finish(Instant::now()));
        let segment = |d: &Path, no: usize| d.join(format!("media/journal/e2-s1/00{no}.log")).exists();
        assert!(segment(&d, 0) && segment(&d, 1));
        sim::insert(&d, |c| c.rule = Some(Box::new(move |op, name| (fault && op == Op::SyncDir && name == "e2-s1").then_some(Fault::Errno(libc::EIO)))));
        store(&d).forget(&[film("New A").key()]).unwrap();
        assert_eq!((segment(&d, 0), segment(&d, 1)), (false, true), "fault {fault}");
        sim::with(|c| c.rule = None);
        store(&d).adopt().unwrap();
        let remembered = std::fs::read_to_string(d.join(FILE)).unwrap().contains("\"gone\"");
        assert_eq!((remembered, d.join("media/journal").join(SWEEP).exists()), (fault, fault), "kept only while it may be needed");
        let left = TestDir::new("media-sweep-left");
        sim::eject().after(Loss::All, &left);
        assert_eq!(segment(&left, 0), fault, "the deletion that wasn't confirmed is undone");
        for run in 0..3 {
            let got = seen(&left);
            assert_eq!((got.get("New A"), got["New B"], got.len()), (None, 5, MAX_ITEMS + 1), "fault {fault}, run {run}");
            store(&left).adopt().unwrap();
        }
        assert!(!std::fs::read_to_string(left.join(FILE)).unwrap().contains("\"gone\""), "after a restart what can be seen is so");
    }
}

/// The same for a title that was in the list: its segment went, unconfirmed, before it was taken out.
#[test]
fn a_title_taken_out_after_its_segment_stays_out() {
    let d = TestDir::new("media-sweep-late");
    play(&d, &[("A", 1), ("B", 2)]);
    let fail = |folder: &'static str| sim::with(|c| c.rule = Some(Box::new(move |op, name| (op == Op::SyncDir && name == folder).then_some(Fault::Errno(libc::EIO)))));
    sim::insert(&d, |_| ());
    fail("e1-s1");
    assert_eq!(places(&store(&d).adopt().unwrap()).len(), 2);
    assert_eq!(segments(&d), 0);
    fail("journal");
    store(&d).forget(&[film("A").key()]).unwrap();
    store(&d).adopt().unwrap();
    let left = TestDir::new("media-sweep-late-left");
    sim::eject().after(Loss::All, &left);
    assert_eq!(segments(&left), 1, "it is back");
    assert_eq!((seen(&left), places(&store(&left).adopt().unwrap())), (of(&[("B", 2)]), of(&[("B", 2)])));
}

/// 5000 titles and 2 MiB, counted in the file as it is written: a restore with more is refused before anything changes, and
/// what grows later stays in its journal, or pushes out only the oldest settings of a series.
#[test]
fn no_list_is_written_past_its_limits() {
    let list = |titles: usize, audio: usize| {
        let items = (0..titles).map(|i| {
            let media = film(&format!("Old/{i}.mkv"));
            (media.key(), Item { media, pos_ms: 1, dur_ms: 2, done: true, s: 0, n: 0, at: 0, audio: "x".repeat(audio), sub: String::new() })
        });
        List { epoch: 1, next_s: 1, items: items.collect(), ..List::default() }
    };
    let text = |l: &List| serde_json::to_vec(&l.text(l.items.values().cloned().collect())).unwrap();
    assert!(FromBackup::read(text(&list(MAX_ITEMS, 0))).is_some());
    for (titles, audio) in [(MAX_ITEMS + 1, 0), (700, 3000), (700, 7000)] {
        let much = list(titles, audio);
        assert!(titles > MAX_ITEMS || text(&much).len() > MAX_BYTES);
        assert!(FromBackup::read(text(&much)).is_none(), "{titles} titles, {audio}");
        let d = TestDir::new("media-limit-restore");
        play(&d, &[("A", 1)]);
        store(&d).adopt().unwrap();
        let before = tree(&d);
        let done = store(&d).stopped(|| ()).unwrap().restore(FromBackup(much));
        assert!(matches!(done, Err(Trouble::Full)), "{titles} titles, {audio}: {done:?}");
        assert_eq!(tree(&d), before);
    }

    // As full as it gets, then one title grows past it.
    let d = TestDir::new("media-limit");
    let titles = (1..).find(|n| list(n + 1, 3000).size() > MAX_BYTES).unwrap();
    store(&d).stopped(|| ()).unwrap().restore(FromBackup(list(titles, 3000))).unwrap();
    let whole = |what: &str| {
        let bytes = std::fs::read(d.join(FILE)).unwrap();
        assert!(bytes.len() <= MAX_BYTES, "{what}: {}", bytes.len());
        assert!(Doc::parse(bytes).list().is_some(), "{what}");
    };
    whole("restored");
    for pos in [2, 3] {
        let mut session = store(&d).begin(|| false).unwrap();
        let long = Note { audio: "y".repeat(9000), ..note("Old/0.mkv", pos) };
        assert!(session.store(long, Why::End, Instant::now()).unwrap().durable);
        assert!(session.finish(Instant::now()));
        let view = store(&d).adopt().unwrap();
        assert!(view.full && places(&view)["Old/0.mkv"] == pos && segments(&d) > 0);
        assert_eq!(seen(&d)["Old/0.mkv"], pos);
        whole("one grew");
    }
    let series = |i: usize, look: usize| Series { kind: Kind::Video, root: "vfat-1".into(), rel: format!("Show {i}"), look: "z".repeat(look), audio: String::new(), sub: String::new() };
    let before = tree(&d);
    assert!(matches!(store(&d).set_series(series(0, 200_000)), Err(Trouble::Full)), "no title goes for a series");
    assert_eq!(tree(&d), before);

    let d = TestDir::new("media-limit-series");
    for i in 0..15 {
        let view = store(&d).set_series(series(i, 200_000)).unwrap();
        assert_eq!(view.series.last().unwrap().rel, format!("Show {i}"));
        assert!(view.series.len() == (i + 1).min(10), "{i}: {}", view.series.len());
        assert!(std::fs::metadata(d.join(FILE)).unwrap().len() <= MAX_BYTES as u64);
    }
    assert!(matches!(store(&d).set_series(series(99, MAX_BYTES)), Err(Trouble::Full)));
    assert_eq!(store(&d).look().unwrap().series.len(), 10);
}

/// The data folder isn't there yet, nor are its parents. Once a place is confirmed, the whole way to it is on the card.
#[test]
fn a_place_in_a_new_data_folder_is_found_again() {
    for fat in [false, true] {
        let start = TestDir::new("media-new-data");
        let confirmed = RefCell::new(false);
        let act = |root: &Path| {
            let session = store(&root.join("a/b/data")).begin(|| false);
            confirmed.replace(session.is_ok_and(|mut s| s.store(note("A", 1), Why::Tick, Instant::now()).unwrap().durable));
        };
        sim::every_cut(&start, insert_plain(fat), act, |left, cut, loss| {
            assert!(cut.is_some() || *confirmed.borrow());
            if *confirmed.borrow() {
                assert_eq!(seen(&left.join("a/b/data")), of(&[("A", 1)]), "fat {fat}, step {cut:?}, {loss:?}");
            }
        });
    }
}

/// One sync of a new folder fails, at each of them in turn, in a data folder that isn't there yet and in one that has only
/// settings. The same program saves again: a place it calls saved is found after a power cut. Folders of the store's own are
/// made anew, so there the next try works.
#[test]
fn a_new_folder_whose_sync_failed_once_costs_no_place() {
    for (fat, settings) in [(false, false), (true, false), (false, true), (true, true)] {
        for bad in ["journal", "media", "data", "b", "a", "card"] {
            let at = format!("fat {fat}, settings {settings}, {bad}");
            let d = TestDir::new("media-new-failed");
            let data = d.join("card/a/b/data");
            std::fs::create_dir_all(if settings { data.as_path() } else { data.ancestors().nth(3).unwrap() }).unwrap();
            if settings {
                std::fs::write(data.join("settings.json"), "{}").unwrap();
            }
            let mut left = 1;
            sim::insert(&d.join("card"), |c| {
                c.fat = fat;
                c.rule = Some(Box::new(move |op, name| {
                    let fail = op == Op::SyncDir && name == bad && left > 0;
                    left -= i32::from(fail);
                    fail.then_some(Fault::Errno(libc::EIO))
                }));
            });
            assert!(matches!(store(&data).begin(|| false), Err(Trouble::Card(_))), "{at}");
            let saved = store(&data).begin(|| false).is_ok_and(|mut s| s.store(note("A", 1), Why::Tick, Instant::now()).unwrap().durable);
            let after = d.join("after");
            sim::eject().after(Loss::All, &after);
            assert_eq!(saved, !settings || ["journal", "media", "data"].contains(&bad), "{at}");
            assert_eq!(seen(&after.join("a/b/data")), of(if saved { &[("A", 1)] } else { &[] }), "{at}");
        }
    }
}

/// Files of a later version are read by that version only.
#[test]
fn a_later_versions_files_are_not_touched() {
    let d = TestDir::new("media-later");
    play(&d, &[("A", 1)]);
    store(&d).adopt().unwrap();
    play(&d, &[("B", 1)]);
    // A line we don't understand, with a good checksum: its segment stays.
    let json = br#"{"v":2,"what":"a line of a later version"}"#;
    let file = d.join("media/journal/e1-s2/000.log");
    let mut bytes = std::fs::read(&file).unwrap();
    bytes.extend(format!("{:08x} ", crc32fast::hash(json)).bytes().chain(json.iter().copied()).chain([b'\n']));
    std::fs::write(&file, &bytes).unwrap();
    store(&d).adopt().unwrap();
    assert_eq!((seen(&d), std::fs::read(&file).unwrap() == bytes), (of(&[("A", 1), ("B", 1)]), true));

    std::fs::write(d.join(FILE), r#"{"schema":2,"places":{}}"#).unwrap();
    let before = tree(&d);
    for result in [store(&d).look().map(|_| ()), store(&d).adopt().map(|_| ()), store(&d).begin(|| false).map(|_| ()), store(&d).stopped(|| ()).unwrap().clear(), store(&d).stopped(|| ()).unwrap().repair(Repair::Fresh)] {
        assert!(matches!(result, Err(Trouble::TooNew)), "{result:?}");
    }
    assert_eq!(tree(&d), before);
}

/// Without anything ever played there is nothing to show, and looking makes no file or folder.
#[test]
fn nothing_played_leaves_nothing_behind() {
    let d = TestDir::new("media-none");
    assert!(store(&d).look().unwrap().items.is_empty() && store(&d).adopt().unwrap().items.is_empty());
    assert!(store(&d.join("not there")).look().unwrap().items.is_empty());
    assert_eq!(std::fs::read_dir(&*d).unwrap().count(), 0);
}

/// Where a folder can only be brought to the card in a way that proves nothing, nothing claims to be saved.
#[test]
fn an_unproven_sync_never_counts_as_saved() {
    let d = TestDir::new("media-unproven");
    play(&d, &[("A", 1)]);
    sim::insert(&d, |c| {
        c.folders_sync = false;
        c.kernel = "4.9.191".into();
    });
    let before = tree(&d);
    assert!(store(&d).begin(|| false).is_err() && store(&d).adopt().is_err());
    sim::eject();
    assert!(tree(&d).keys().filter(|p| p.extension().is_some_and(|e| e == "log")).eq(before.keys().filter(|p| p.extension().is_some_and(|e| e == "log"))));
    assert_eq!(seen(&d), of(&[("A", 1)]), "still there");
    // The same for a session that began before. Its entries are written but not called saved: they stay in memory, the player
    // is told after 20 seconds, and once the card can be trusted they go into a new segment.
    let t = Instant::now();
    let after = |s: u64| t + Duration::from_secs(s);
    let mut session = store(&d).begin(|| false).unwrap();
    let folder = d.join(format!("media/journal/e1-s{}", session.number()));
    sim::insert(&d, |c| {
        c.folders_sync = false;
        c.kernel = "4.9.191".into();
    });
    assert!(!session.store(note("A", 2), Why::Switch, t).unwrap().durable);
    assert!(!session.store(note("B", 3), Why::Tick, after(1)).unwrap().durable);
    session.tick(t + RETRY);
    assert_eq!((session.in_trouble(after(19)), session.in_trouble(t + TELL_AFTER)), (false, true));
    sim::with(|c| c.folders_sync = true);
    session.tick(after(11));
    assert!(session.in_trouble(after(20)), "not tried again before its time");
    session.tick(t + 2 * RETRY);
    assert!(!session.in_trouble(after(60)));
    let segment = |no: usize| std::fs::read_to_string(folder.join(format!("00{no}.log"))).unwrap();
    assert_eq!([0, 1, 2].map(|no| segment(no).lines().filter(|l| l.contains("\"item\"")).count()), [1, 2, 2], "nothing is added to a segment that proves nothing");
    assert!(segment(2).contains("\"torn\":1") && [0, 1, 2].iter().all(|no| !segment(*no).contains("\"ok\":1")));
    assert!(session.finish(after(21)));
    let left = TestDir::new("media-unproven-left");
    sim::eject().after(Loss::All, &left);
    assert_eq!(seen(&left), of(&[("A", 2), ("B", 3)]));
}
