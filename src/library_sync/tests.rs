//! Two (or three) devices sharing one folder, as Syncthing would leave it once both are in step: each pass reads
//! the others' files from it. Edits are made with the App's own types; the time of an edit is the file's mtime,
//! set by the test.

use super::*;
use crate::curator::lens::Lens;
use crate::play_log::{Game, Session};
use crate::testutil::TestDir;
use std::fs;
use std::time::{Duration, UNIX_EPOCH};

const ZELDA: &str = "/storage/roms/gb/Legend of Zelda, The - Link's Awakening (USA, Europe) (Rev 2).gb";
const TETRIS: &str = "/storage/roms/gb/Tetris (World) (Rev 1).gb";
/// Far after any real clock in a test run: mtimes are taken as they are.
const NOW: u64 = 4_000_000_000_000;
/// An hour in milliseconds, and the base of the made-up times (2027).
const H: u64 = 3_600_000;
const T0: u64 = 1_800_000_000_000;

fn root(name: &str) -> crate::testutil::TestDir {
    let d = TestDir::new(&format!("libsync-{name}"));
    fs::create_dir_all(&d).unwrap();
    d
}

struct Device {
    data: PathBuf,
    me: String,
    root: PathBuf,
    /// The play log (None: Play history off).
    log: Option<Arc<Log>>,
    /// Games of the library by key, where this device keeps them elsewhere.
    games: Vec<PathBuf>,
}

impl Device {
    fn new(root: &Path, me: &str) -> Device {
        let data = root.join(format!("data-{me}"));
        fs::create_dir_all(&data).unwrap();
        // The folder both share is each one's own `library-sync`, as Syncthing leaves it.
        fs::create_dir_all(root.join("library-sync")).unwrap();
        std::os::unix::fs::symlink(root.join("library-sync"), super::root(&data)).unwrap();
        Device {
            data,
            me: me.to_string(),
            root: root.join("library-sync"),
            log: None,
            games: Vec::new(),
        }
    }

    fn meta(&self) -> LibraryMeta {
        LibraryMeta::load(&self.data)
    }

    fn favs(&self) -> Favorites {
        Favorites::load(&self.data)
    }

    fn prefs(&self) -> CuratorPrefs {
        CuratorPrefs::load(&self.data)
    }

    /// Sets the time a file was last written: the time of the edit made in it.
    fn at(&self, file: &str, t: u64) {
        let f = fs::File::options().write(true).open(self.data.join(file)).unwrap();
        f.set_modified(UNIX_EPOCH + Duration::from_millis(t)).unwrap();
    }

    fn edit_meta(&self, t: u64, f: impl FnOnce(&mut LibraryMeta)) {
        let mut m = self.meta();
        f(&mut m);
        self.at("library.json", t);
    }

    fn star(&self, t: u64, path: &str, name: &str) {
        let mut f = self.favs();
        f.toggle("gb", name, Path::new(path)).unwrap();
        self.at("favorites.json", t);
    }

    fn pass(&self) -> Outcome {
        let idx = index(self.games.iter().map(PathBuf::as_path));
        let find = |k: &str| idx.get(k).cloned().flatten();
        pass(&Setup {
            data_dir: &self.data,
            root: &self.root,
            me: &self.me,
            now: NOW,
            log: self.log.clone(),
            find: &find,
        })
    }

    /// A whole round: pass, apply, write the own folder (what the App does).
    fn sync(&self) -> (Outcome, Applied) {
        let out = self.pass();
        let applied = self.apply(&out);
        store(&self.data, &self.root, &self.me, &out).unwrap();
        (out, applied)
    }

    fn apply(&self, out: &Outcome) -> Applied {
        let (mut m, mut f, mut p) = (self.meta(), self.favs(), self.prefs());
        let (applied, saved) = super::apply(&out.changes, &mut m, &mut f, &mut p, &self.data);
        saved.unwrap();
        applied
    }

    fn get(&self, path: &str) -> GameMeta {
        self.meta().get(Path::new(path))
    }

    fn starred(&self, path: &str) -> bool {
        self.favs().contains(Path::new(path))
    }
}

fn pair(name: &str) -> (crate::testutil::TestDir, Device, Device) {
    let r = root(name);
    let a = Device::new(&r, "AAAAAAA-AAAAAAA");
    let b = Device::new(&r, "BBBBBBB-BBBBBBB");
    (r, a, b)
}

/// The pair in `from` once more in a folder of its own: every file with its time, hard links as hard links, and the links
/// that lead into `from` leading into the copy.
fn copy_of(from: &Path, a: &Device, b: &Device, name: &str) -> (crate::testutil::TestDir, Device, Device) {
    fn copy(from: &Path, to: &Path, (old, new): (&Path, &Path), linked: &mut std::collections::HashMap<u64, PathBuf>) {
        use std::os::unix::fs::MetadataExt as _;
        for e in fs::read_dir(from).unwrap() {
            let here = e.unwrap().path();
            let there = to.join(here.file_name().unwrap());
            let m = fs::symlink_metadata(&here).unwrap();
            if m.is_symlink() {
                let target = fs::read_link(&here).unwrap();
                std::os::unix::fs::symlink(target.strip_prefix(old).map_or_else(|_| target.clone(), |t| new.join(t)), there).unwrap();
                continue;
            }
            if m.is_dir() {
                fs::create_dir(&there).unwrap();
                copy(&here, &there, (old, new), linked);
            } else if let Some(first) = linked.get(&m.ino()) {
                fs::hard_link(first, there).unwrap();
                continue;
            } else {
                fs::copy(&here, &there).unwrap();
                linked.insert(m.ino(), there.clone());
            }
            fs::File::open(&there).unwrap().set_modified(m.modified().unwrap()).unwrap();
        }
    }
    let r = root(name);
    copy(from, &r, (from, &r), &mut Default::default());
    let device = |d: &Device| Device {
        data: r.join(d.data.file_name().unwrap()),
        me: d.me.clone(),
        root: r.join(d.root.file_name().unwrap()),
        log: d.log.clone(),
        games: d.games.clone(),
    };
    let (a, b) = (device(a), device(b));
    (r, a, b)
}

#[test]
fn keys_are_system_and_file_name_and_device_folders_the_start_of_the_id() {
    assert_eq!(game_key(Path::new(TETRIS)).as_deref(), Some("gb/Tetris (World) (Rev 1).gb"));
    assert_eq!(
        game_key(Path::new("/storage/roms/psx/Final Fantasy VII/FF7 (Disc 1).chd")).as_deref(),
        Some("psx/FF7 (Disc 1).chd"),
        "a subfolder keeps its system"
    );
    assert_eq!(
        game_key(Path::new("/media/usb/snes/Contra III.smc")).as_deref(),
        Some("snes/Contra III.smc"),
        "outside the roms: the folder"
    );
    assert_eq!(game_key(Path::new("/storage/roms/loose.gb")), None, "no system folder");
    assert_eq!(
        device_folder("P7T4NX2-24CSKCT-ABCDEFG-HIJKLMN-OPQRSTU-VWXYZ23-4567ABC-DEFGHIJ").as_deref(),
        Some("P7T4NX2-24CSKCT")
    );
    assert_eq!(device_folder(""), None);
    assert_eq!(device_folder("../../x-y"), None, "nothing that could leave the folder");
}

#[test]
fn both_edit_different_games_and_both_end_with_both() {
    let (_r, a, b) = pair("different");
    a.edit_meta(T0, |m| m.set_status(Path::new(ZELDA), Status::Playing).unwrap());
    b.edit_meta(T0 + H, |m| m.set_status(Path::new(TETRIS), Status::Completed).unwrap());
    b.star(T0 + H, TETRIS, "Tetris");
    let (out, _) = a.sync();
    assert!(out.changes.is_empty() && out.devices.is_empty(), "nothing from B yet");
    let (out, applied) = b.sync();
    assert_eq!(out.devices, ["AAAAAAA-AAAAAAA"]);
    assert_eq!(applied.applied, 1, "{:?}", out.changes);
    let (_, applied) = a.sync();
    assert_eq!(applied.applied, 2, "Tetris' status and star");
    for d in [&a, &b] {
        assert_eq!(d.get(ZELDA).status, Status::Playing, "{}", d.me);
        assert_eq!(d.get(TETRIS).status, Status::Completed, "{}", d.me);
        assert!(d.starred(TETRIS) && !d.starred(ZELDA), "{}", d.me);
    }
    // In step: another round changes nothing and writes nothing.
    let (out, _) = a.sync();
    assert!(out.changes.is_empty() && !out.state_changed, "{:?}", out.changes);
    let (out, _) = b.sync();
    assert!(out.changes.is_empty() && !out.state_changed, "{:?}", out.changes);
}

#[test]
fn the_same_game_edited_in_different_fields_keeps_both() {
    let (_r, a, b) = pair("fields");
    a.edit_meta(T0, |m| m.set_note(Path::new(ZELDA), "after the first boss").unwrap());
    b.edit_meta(T0 + H, |m| m.set_rating(Path::new(ZELDA), 4).unwrap());
    a.sync();
    b.sync();
    a.sync();
    for d in [&a, &b] {
        let z = d.get(ZELDA);
        assert_eq!((z.note.as_str(), z.rating), ("after the first boss", 4), "{}", d.me);
    }
}

#[test]
fn the_same_field_goes_to_the_later_edit_whichever_device_syncs_first() {
    for newer_first in [false, true] {
        let (_r, a, b) = pair(if newer_first { "same-newer-first" } else { "same-older-first" });
        // A paused at T0, B completed an hour later; neither had seen the other.
        a.edit_meta(T0, |m| m.set_status(Path::new(ZELDA), Status::Paused).unwrap());
        b.edit_meta(T0 + H, |m| m.set_status(Path::new(ZELDA), Status::Completed).unwrap());
        if newer_first {
            b.sync();
            a.sync();
            b.sync();
        } else {
            a.sync();
            b.sync();
            a.sync();
        }
        for d in [&a, &b] {
            assert_eq!(d.get(ZELDA).status, Status::Completed, "newer first: {newer_first}, {}", d.me);
        }
    }
}

#[test]
fn a_removal_beats_an_older_edit_and_loses_to_a_newer_one() {
    let (_r, a, b) = pair("delete");
    a.star(T0, ZELDA, "Link's Awakening");
    a.sync();
    b.sync();
    assert!(b.starred(ZELDA), "the star arrived");
    // B writes a note (T0+1h); A unstars (T0+2h). Both kept: the star is gone, the note stays.
    b.edit_meta(T0 + H, |m| m.set_note(Path::new(ZELDA), "water temple").unwrap());
    a.star(T0 + 2 * H, ZELDA, "Link's Awakening");
    assert!(!a.starred(ZELDA));
    b.sync();
    a.sync();
    b.sync();
    for d in [&a, &b] {
        assert!(!d.starred(ZELDA), "unstarred everywhere: {}", d.me);
        assert_eq!(d.get(ZELDA).note, "water temple", "{}", d.me);
    }
    // A note removed on A (T0+3h) and changed on B before that (T0+2.5h): removed.
    b.edit_meta(T0 + 5 * H / 2, |m| m.set_note(Path::new(ZELDA), "fire temple").unwrap());
    a.edit_meta(T0 + 3 * H, |m| m.set_note(Path::new(ZELDA), "").unwrap());
    a.sync();
    b.sync();
    a.sync();
    for d in [&a, &b] {
        assert_eq!(d.get(ZELDA).note, "", "{}", d.me);
    }
    // And starred again later on B: starred everywhere (the tombstone is older).
    b.star(T0 + 4 * H, ZELDA, "Link's Awakening");
    b.sync();
    a.sync();
    assert!(a.starred(ZELDA) && b.starred(ZELDA));
    let text = fs::read_to_string(a.root.join(&a.me).join(STATE_FILE)).unwrap();
    assert!(text.contains("\"note\"") && text.contains("null"), "the removed note is a tombstone: {text}");
}

#[test]
fn hidden_games_and_ratings_follow_and_say_the_lists_need_reading() {
    let (_r, a, b) = pair("hidden");
    a.edit_meta(T0, |m| {
        m.set_hidden(Path::new(TETRIS), true).unwrap();
        m.set_rating(Path::new(ZELDA), 9).unwrap();
    });
    a.sync();
    let (_, applied) = b.sync();
    assert!(applied.hidden && applied.library);
    assert!(b.get(TETRIS).hidden);
    assert_eq!(b.get(ZELDA).rating, RATING_MAX);
    b.edit_meta(T0 + H, |m| m.set_hidden(Path::new(TETRIS), false).unwrap());
    b.sync();
    let (_, applied) = a.sync();
    assert!(applied.hidden);
    assert!(!a.get(TETRIS).hidden);
}

#[test]
fn case_stickers_follow_and_come_off_again() {
    use crate::case_stickers::{CaseStickers, Kind};
    let (_r, a, b) = pair("case");
    let mut on = CaseStickers::default();
    on.set(Kind::Completed, true, 0);
    on.set(Kind::Goty, true, 1993);
    a.edit_meta(T0, |m| m.set_case_stickers(Path::new(ZELDA), on).unwrap());
    a.sync();
    let (_, applied) = b.sync();
    assert!(applied.library);
    assert_eq!(b.get(ZELDA).case, on);
    b.edit_meta(T0 + H, |m| m.set_case_stickers(Path::new(ZELDA), CaseStickers::default()).unwrap());
    b.sync();
    a.sync();
    assert!(a.get(ZELDA).case.is_empty());
}

#[test]
fn play_history_is_the_union_of_sessions_each_once() {
    let (_r, mut a, mut b) = pair("history");
    let session = |game: usize, start: u64, secs: u64| Session {
        game,
        start,
        tz: 3600,
        secs,
        ended: true,
        emulator: "pocket-core/gambatte".into(),
        ..Session::default()
    };
    let zelda = Game {
        path: ZELDA.into(),
        name: "Link's Awakening".into(),
        system: "gb".into(),
    };
    let tetris = Game {
        path: TETRIS.into(),
        name: "Tetris".into(),
        system: "gb".into(),
    };
    // Play history starts at 2026 times; T0 is in milliseconds.
    let s0 = 1_790_000_000;
    a.log = Some(Arc::new(play_log::build(
        vec![zelda.clone()],
        vec![session(0, s0, 1800), session(0, s0 + 86_400, 600)],
        vec![],
        vec![],
    )));
    b.log = Some(Arc::new(play_log::build(
        vec![tetris.clone(), zelda.clone()],
        vec![session(0, s0 + 3600, 900), session(1, s0 + 7200, 1200)],
        vec![],
        vec![],
    )));
    a.sync();
    let (out, _) = b.sync();
    let extra = out.extra.unwrap();
    assert_eq!(extra.sessions.len(), 2, "A's two sessions, shown on B: {extra:?}");
    assert!(extra.sessions.iter().all(|s| extra.games[s.game].path == ZELDA));
    let (out, _) = a.sync();
    let extra = out.extra.unwrap();
    assert_eq!(extra.sessions.len(), 2, "B's two, each once though B's file holds A's too: {extra:?}");
    assert_eq!(out.history.as_ref().unwrap().sessions.len(), 4);
    // The pages see the sum: four sessions, Zelda's three on one game.
    let all = play_log::combine(a.log.as_ref().unwrap(), &extra);
    assert_eq!(all.sessions.len(), 4);
    let z = all.find(ZELDA).unwrap();
    assert_eq!(all.sessions.iter().filter(|s| s.game == z).count(), 3);
    assert_eq!(all.sessions.iter().map(|s| s.secs).sum::<u64>(), 1800 + 600 + 900 + 1200);
    // A third round with nothing new writes nothing.
    let (out, _) = b.sync();
    assert!(!out.history_changed && out.extra.unwrap().sessions.len() == 2);
    // With Play history off a device reads and writes no history.
    a.log = None;
    let (out, _) = a.sync();
    assert!(out.history.is_none() && out.extra.is_none());
}

#[test]
fn a_damaged_or_strange_file_from_another_device_leaves_the_local_data_alone() {
    let (_r, a, b) = pair("corrupt");
    a.edit_meta(T0, |m| m.set_note(Path::new(ZELDA), "keep me").unwrap());
    a.star(T0, TETRIS, "Tetris");
    a.sync();
    let bdir = b.root.join(&b.me);
    fs::create_dir_all(&bdir).unwrap();
    for bad in [
        &b""[..],
        b"{\"version\":1,\"games\":{",
        b"\x00\x00\x00",
        b"[1,2,3]",
        b"{\"version\":1,\"games\":{\"gb/x.gb\":{\"f\":{\"note\":{\"v\":5}}}}}",
    ] {
        fs::write(bdir.join(STATE_FILE), bad).unwrap();
        fs::write(bdir.join(HISTORY_FILE), bad).unwrap();
        let (out, applied) = a.sync();
        assert!(out.changes.is_empty() && applied == Applied::default(), "{bad:?}: {:?}", out.changes);
        assert!(!out.problems.is_empty(), "said in the log: {bad:?}");
        assert_eq!(a.get(ZELDA).note, "keep me");
        assert!(a.starred(TETRIS));
    }
    // A folder that is no device's, a file in place of a folder: nothing read, nothing broken.
    fs::write(a.root.join("stray.txt"), "x").unwrap();
    fs::create_dir_all(a.root.join(".stfolder")).unwrap();
    let (out, _) = a.sync();
    assert!(out.changes.is_empty());
    assert_eq!(a.get(ZELDA).note, "keep me");
}

#[test]
fn what_a_newer_version_wrote_is_carried_and_never_overwritten() {
    let (_r, a, b) = pair("newer");
    a.edit_meta(T0, |m| m.set_status(Path::new(ZELDA), Status::Playing).unwrap());
    a.sync();
    // B (a newer pocket-ui) has a status this version doesn't know and a field of its own.
    let mut theirs = State {
        version: 2,
        device: b.me.clone(),
        ..State::default()
    };
    let rec = theirs.games.entry(game_key(Path::new(ZELDA)).unwrap()).or_default();
    rec.f.insert(
        "status".into(),
        Reg {
            v: Value::String("replaying".into()),
            t: T0 + H,
            d: b.me.clone(),
        },
    );
    rec.f.insert(
        "mood".into(),
        Reg {
            v: Value::String("calm".into()),
            t: T0 + H,
            d: b.me.clone(),
        },
    );
    fs::create_dir_all(b.root.join(&b.me)).unwrap();
    fs::write(b.root.join(&b.me).join(STATE_FILE), serde_json::to_vec(&theirs).unwrap()).unwrap();
    let (out, _) = a.sync();
    assert!(out.changes.is_empty(), "nothing this version can't hold: {:?}", out.changes);
    assert_eq!(a.get(ZELDA).status, Status::Playing, "kept as it was");
    // Carried on in A's own file, so a third device of the newer version gets it.
    let own: State = serde_json::from_slice(&fs::read(a.root.join(&a.me).join(STATE_FILE)).unwrap()).unwrap();
    let z = &own.games[&game_key(Path::new(ZELDA)).unwrap()];
    assert_eq!(z.f["mood"].v, "calm");
    assert_eq!(z.f["status"].v, "replaying");
    // And a second round does not take A's own older value for a new edit.
    let (out, _) = a.sync();
    assert!(!out.state_changed && out.changes.is_empty());
}

#[test]
fn an_edit_made_while_the_pass_ran_stays_and_wins_next_time() {
    let (_r, a, b) = pair("concurrent");
    b.edit_meta(T0, |m| m.set_note(Path::new(ZELDA), "from B").unwrap());
    b.sync();
    let out = a.pass();
    assert_eq!(out.changes.len(), 1);
    // The player writes a note on A before the result is applied.
    a.edit_meta(T0 + H, |m| m.set_note(Path::new(ZELDA), "typed on A").unwrap());
    let applied = a.apply(&out);
    assert_eq!((applied.applied, applied.skipped), (0, 1));
    assert_eq!(a.get(ZELDA).note, "typed on A");
    store(&a.data, &a.root, &a.me, &out).unwrap();
    a.sync();
    b.sync();
    assert_eq!(b.get(ZELDA).note, "typed on A", "the later edit went over");
}

#[test]
fn a_pass_never_applied_is_simply_done_again() {
    let (_r, a, b) = pair("crash");
    b.edit_meta(T0, |m| m.set_status(Path::new(TETRIS), Status::Dropped).unwrap());
    b.sync();
    // A's pass found the change, and pocket-ui stopped before applying it (nothing stored either).
    let first = a.pass();
    assert_eq!(first.changes.len(), 1);
    // Meanwhile A's library.json was written for something else (a game's time): still B's status arrives.
    a.edit_meta(T0 + H, |m| m.record_session(Path::new(ZELDA), 600));
    let (again, applied) = a.sync();
    assert_eq!(again.changes, first.changes);
    assert_eq!(applied.applied, 1);
    assert_eq!(a.get(TETRIS).status, Status::Dropped);
}

#[test]
fn a_game_kept_in_another_folder_is_found_by_its_key() {
    let (_r, a, mut b) = pair("paths");
    let here = "/storage/roms/psx/Final Fantasy VII/FF7 (Disc 1).chd";
    let there = "/storage/roms/psx/FF7 (Disc 1).chd";
    b.games = vec![PathBuf::from(here)];
    a.star(T0, there, "Final Fantasy VII");
    a.edit_meta(T0, |m| m.set_status(Path::new(there), Status::Playing).unwrap());
    a.sync();
    b.sync();
    assert!(b.starred(here) && !b.starred(there));
    assert_eq!(b.get(here).status, Status::Playing);
    // B's own edit of it goes back to A's path.
    b.edit_meta(T0 + H, |m| m.set_note(Path::new(here), "disc 2 next").unwrap());
    b.sync();
    a.sync();
    assert_eq!(a.get(there).note, "disc 2 next");
    // Two files with one key on a device are left out there, not mixed up.
    let local = Local::of(
        &{
            let mut m = b.meta();
            m.set_note(Path::new("/storage/roms/psx/Other/FF7 (Disc 1).chd"), "another game").unwrap();
            m
        },
        &b.favs(),
        &b.prefs(),
    );
    assert!(local.ambiguous.contains_key("psx/FF7 (Disc 1).chd") && !local.games.contains_key("psx/FF7 (Disc 1).chd"));
}

#[test]
fn stickers_travel_by_name_and_a_rename_follows() {
    let (_r, a, b) = pair("stickers");
    a.edit_meta(T0, |m| {
        let couch = m.add_sticker("Couch co-op").unwrap();
        m.toggle_sticker(Path::new(ZELDA), couch).unwrap();
        m.set_sticker_pinned(couch, true).unwrap();
    });
    // B has stickers of its own: other ids, and ids are never compared.
    b.edit_meta(T0, |m| {
        let bed = m.add_sticker("Before bed").unwrap();
        m.toggle_sticker(Path::new(TETRIS), bed).unwrap();
    });
    a.sync();
    b.sync();
    a.sync();
    for d in [&a, &b] {
        let m = d.meta();
        let name_of = |path: &str| -> Vec<String> {
            m.get(Path::new(path))
                .stickers
                .iter()
                .filter_map(|id| m.stickers().iter().find(|s| s.id == *id))
                .map(|s| s.name.clone())
                .collect()
        };
        assert_eq!(name_of(ZELDA), ["Couch co-op"], "{}", d.me);
        assert_eq!(name_of(TETRIS), ["Before bed"], "{}", d.me);
        assert!(m.stickers().iter().find(|s| s.name == "Couch co-op").unwrap().pinned, "{}", d.me);
    }
    // Renamed on B: the old name goes, the new one is on the same games.
    b.edit_meta(T0 + H, |m| {
        let id = m.stickers().iter().find(|s| s.name == "Couch co-op").unwrap().id;
        m.rename_sticker(id, "Two players").unwrap();
    });
    b.sync();
    a.sync();
    let m = a.meta();
    let names: Vec<&str> = m.stickers().iter().map(|s| s.name.as_str()).collect();
    assert!(names.contains(&"Two players") && !names.contains(&"Couch co-op"), "{names:?}");
    let two = m.stickers().iter().find(|s| s.name == "Two players").unwrap().id;
    assert_eq!(m.get(Path::new(ZELDA)).stickers, [two]);
    // Deleted on A (later): gone on B too.
    a.edit_meta(T0 + 2 * H, |m| m.delete_sticker(two).unwrap());
    a.sync();
    b.sync();
    assert!(b.meta().stickers().iter().all(|s| s.name != "Two players"));
    assert!(b.get(ZELDA).stickers.is_empty());
}

#[test]
fn smart_shelves_are_made_unpinned_and_removed_on_the_other_device() {
    let (_r, a, b) = pair("shelves");
    let mut p = a.prefs();
    let mut lens = Lens::default();
    lens.picks.insert("status".into(), vec!["playing".to_string()]);
    p.add_shelf("Now playing", lens.clone());
    p.shelves[0].pinned = false;
    assert!(p.save(&a.data));
    a.at(crate::curator::prefs::FILE, T0);
    a.sync();
    let (_, applied) = b.sync();
    assert!(applied.shelves);
    let shelves = b.prefs().shelves;
    assert_eq!(shelves.len(), 1);
    assert_eq!((shelves[0].name.as_str(), shelves[0].pinned, &shelves[0].lens), ("Now playing", false, &lens));
    // Removed on B: removed on A.
    let mut p = b.prefs();
    p.shelves.clear();
    assert!(p.save(&b.data));
    b.at(crate::curator::prefs::FILE, T0 + H);
    b.sync();
    a.sync();
    assert!(a.prefs().shelves.is_empty());
}

#[test]
fn switched_off_nothing_is_read_and_edits_made_meanwhile_go_over_when_it_is_back() {
    assert!(!wanted(&crate::sync::Prefs::default()), "off at the start");
    assert!(
        !wanted(&crate::sync::Prefs {
            library: true,
            ..Default::default()
        }),
        "only with Syncthing on"
    );
    assert!(wanted(&crate::sync::Prefs {
        enabled: true,
        library: true,
        ..Default::default()
    }));
    let (_r, a, b) = pair("off");
    a.edit_meta(T0, |m| m.set_status(Path::new(ZELDA), Status::Playing).unwrap());
    a.sync();
    b.sync();
    // B is switched off (no passes) and edits; A edits another game.
    b.edit_meta(T0 + H, |m| m.set_note(Path::new(ZELDA), "made while off").unwrap());
    a.edit_meta(T0 + 2 * H, |m| m.set_status(Path::new(TETRIS), Status::Completed).unwrap());
    a.sync();
    assert_eq!(b.get(TETRIS).status, Status::NotStarted, "nothing arrives while off");
    // Back on: both ways.
    b.sync();
    a.sync();
    assert_eq!(a.get(ZELDA).note, "made while off");
    assert_eq!(b.get(TETRIS).status, Status::Completed);
}

#[test]
fn a_fresh_device_takes_everything_and_sends_nothing_back() {
    let (r, a, _b) = pair("fresh");
    a.edit_meta(T0, |m| {
        m.set_status(Path::new(ZELDA), Status::Completed).unwrap();
        m.set_note(Path::new(ZELDA), "100%").unwrap();
    });
    a.star(T0, ZELDA, "Link's Awakening");
    a.sync();
    // A re-flashed card: a new device ID, nothing on it.
    let c = Device::new(&r, "CCCCCCC-CCCCCCC");
    let (out, applied) = c.sync();
    assert_eq!(applied.applied, 3, "{:?}", out.changes);
    assert!(c.starred(ZELDA));
    assert_eq!(c.get(ZELDA).note, "100%");
    // Its own file holds A's values with A's times, no new ones of its own.
    let own: State = serde_json::from_slice(&fs::read(c.root.join(&c.me).join(STATE_FILE)).unwrap()).unwrap();
    assert!(own.games.values().flat_map(|r| r.f.values()).all(|r| r.d == a.me));
}

#[test]
fn the_syncthing_folder_is_the_one_a_pass_reads() {
    let dir = &crate::sync::Share::Library.dirs()[0];
    assert_eq!(Path::new(dir.path), super::root(Path::new(crate::sync::DATA_DIR)));
    assert_eq!(dir.id, "pocket-library");
    // Our temporary files and last good copies are never sent.
    assert!(dir.ignore.contains(&"*.tmp") && dir.ignore.contains(&"*.bak"));
}

#[test]
fn a_sticker_deleted_on_one_device_stays_where_the_other_put_it_on_later() {
    let (_r, a, b) = pair("sticker-race");
    a.edit_meta(T0, |m| {
        let id = m.add_sticker("Couch co-op").unwrap();
        m.toggle_sticker(Path::new(ZELDA), id).unwrap();
    });
    a.sync();
    b.sync();
    // A deletes it (T0+1h); B, not knowing, puts it on Tetris (T0+2h).
    a.edit_meta(T0 + H, |m| {
        let id = m.stickers()[0].id;
        m.delete_sticker(id).unwrap();
    });
    b.edit_meta(T0 + 2 * H, |m| {
        let id = m.stickers()[0].id;
        m.toggle_sticker(Path::new(TETRIS), id).unwrap();
    });
    a.sync();
    b.sync();
    a.sync();
    b.sync();
    for d in [&a, &b] {
        let m = d.meta();
        let couch = m
            .stickers()
            .iter()
            .find(|s| s.name == "Couch co-op")
            .unwrap_or_else(|| panic!("kept on {}", d.me))
            .id;
        assert_eq!(m.get(Path::new(TETRIS)).stickers, [couch], "{}", d.me);
        assert!(m.get(Path::new(ZELDA)).stickers.is_empty(), "taken off where A deleted it: {}", d.me);
    }
}

/// Everything a device can lose with `library.json`, `favorites.json` and `curator.json`, on A at `T0` and synced to B.
fn full_pair(name: &str) -> (crate::testutil::TestDir, Device, Device) {
    let (r, a, b) = pair(name);
    a.edit_meta(T0, |m| {
        let id = m.add_sticker("Couch co-op").unwrap();
        m.toggle_sticker(Path::new(ZELDA), id).unwrap();
        m.set_status(Path::new(ZELDA), Status::Completed).unwrap();
        m.set_rating(Path::new(ZELDA), 5).unwrap();
        m.set_note(Path::new(ZELDA), "100%").unwrap();
        m.set_note(Path::new(TETRIS), "level 9").unwrap();
    });
    a.star(T0, ZELDA, "Link's Awakening");
    a.star(T0, TETRIS, "Tetris");
    a.shelves(T0, &["Racing", "Puzzles"]);
    a.sync();
    b.sync();
    assert_whole(&b, "before anything went wrong");
    (r, a, b)
}

fn assert_whole(d: &Device, when: &str) {
    let z = d.get(ZELDA);
    assert_eq!((z.status, z.rating, z.note.as_str(), z.stickers.len()), (Status::Completed, 5, "100%", 1), "{when}: Zelda on {}", d.me);
    assert_eq!(d.get(TETRIS).note, "level 9", "{when}: Tetris on {}", d.me);
    assert_eq!(d.meta().stickers().len(), 1, "{when}: the sticker on {}", d.me);
    assert!(d.starred(ZELDA) && d.starred(TETRIS), "{when}: the stars on {}", d.me);
    let mut shelves: Vec<String> = d.prefs().shelves.into_iter().map(|s| s.name).collect();
    shelves.sort();
    assert_eq!(shelves, ["Puzzles", "Racing"], "{when}: the shelves on {}", d.me);
}

impl Device {
    fn shelves(&self, t: u64, names: &[&str]) {
        let mut p = self.prefs();
        for n in names {
            p.add_shelf(n, Lens::default());
        }
        assert!(p.save(&self.data));
        self.at("curator.json", t);
    }

    /// Neither the file nor its last good copy can be read, both written at `t`.
    fn damage(&self, file: &str, t: u64) {
        for name in [file.to_string(), format!("{file}.bak")] {
            fs::write(self.data.join(&name), b"\0\0{\"cut").unwrap();
            self.at(&name, t);
        }
    }

    fn own_state(&self) -> State {
        serde_json::from_slice(&fs::read(self.root.join(&self.me).join(STATE_FILE)).unwrap()).unwrap()
    }
}

fn tombstones(s: &State) -> Vec<String> {
    SPACES.iter().flat_map(|sp| space_of(s, *sp)).flat_map(|(k, r)| r.f.iter().filter(|(_, r)| r.v.is_null()).map(move |(f, _)| format!("{k}: {f}"))).collect()
}

const LISTS: [&str; 3] = ["library.json", "favorites.json", "curator.json"];

/// A list that can't be read on one device, its last good copy neither: nothing is removed anywhere, and the lists come back,
/// whichever device syncs first.
#[test]
fn an_unreadable_list_removes_nothing_anywhere_and_comes_back() {
    for file in LISTS {
        for partner_first in [false, true] {
            let (_r, a, b) = full_pair("own-damaged");
            a.damage(file, T0 + H);
            if partner_first {
                b.sync();
            }
            let (out, _) = a.sync();
            assert!(!out.problems.is_empty(), "{file}: said in the log");
            assert_eq!(tombstones(&a.own_state()), Vec::<String>::new(), "{file}");
            b.sync();
            a.sync();
            assert_whole(&b, file);
            assert_whole(&a, file);
        }
    }
}

/// The player goes on with the empty lists of such a start, before any sync: their new entry counts, what the new file lacks
/// is still no removal, and the damaged file is kept.
#[test]
fn saving_after_an_unreadable_start_removes_nothing_anywhere() {
    const MARIO: &str = "/storage/roms/gb/Super Mario Land (World).gb";
    for file in LISTS {
        let (_r, a, b) = full_pair("ui-saved");
        a.damage(file, T0 + H);
        match file {
            "library.json" => a.edit_meta(T0 + 2 * H, |m| m.set_note(Path::new(MARIO), "new").unwrap()),
            "favorites.json" => a.star(T0 + 2 * H, MARIO, "Super Mario Land"),
            _ => {
                let p = a.prefs();
                assert!(p.shelves.is_empty() && p.save(&a.data));
                a.at(file, T0 + 2 * H);
            }
        }
        assert!(a.data.join(format!("{file}.damaged")).is_file(), "{file}");
        a.sync();
        assert_eq!(tombstones(&a.own_state()), Vec::<String>::new(), "{file}");
        b.sync();
        assert_whole(&b, file);
        assert_whole(&a, file);
        for d in [&a, &b] {
            match file {
                "library.json" => assert_eq!(d.get(MARIO).note, "new", "{}", d.me),
                "favorites.json" => assert!(d.starred(MARIO), "{}", d.me),
                _ => {}
            }
        }
    }
}

/// Once the lists are whole again, removing works as ever: the note of a partial file does not outlive the sync that filled it.
#[test]
fn after_the_lists_came_back_a_removal_is_a_removal_again() {
    let (_r, a, b) = full_pair("healed");
    a.damage("favorites.json", T0 + H);
    a.damage("library.json", T0 + H);
    a.edit_meta(T0 + 2 * H, |m| m.set_note(Path::new(TETRIS), "level 9").unwrap());
    a.star(T0 + 2 * H, TETRIS, "Tetris");
    a.sync();
    assert_whole(&a, "healed");
    a.star(T0 + 3 * H, ZELDA, "Link's Awakening"); // starred: this takes the star off
    a.edit_meta(T0 + 3 * H, |m| m.set_note(Path::new(ZELDA), "").unwrap());
    a.sync();
    b.sync();
    assert!(!b.starred(ZELDA) && b.starred(TETRIS));
    assert_eq!((b.get(ZELDA).note.as_str(), b.get(ZELDA).status), ("", Status::Completed));
}

/// A list that is gone altogether (a card check moved it away) on a device that has synced before is no removal either.
#[test]
fn a_list_that_vanished_comes_back_even_after_a_save() {
    for file in LISTS {
        for save_first in [false, true] {
            let (_r, a, b) = full_pair("vanished");
            fs::remove_file(a.data.join(file)).unwrap();
            fs::remove_file(a.data.join(format!("{file}.bak"))).unwrap();
            if save_first {
                a.meta().save_now().unwrap();
                a.favs().save_now().unwrap();
                assert!(a.prefs().save(&a.data));
                a.at(file, T0 + 2 * H);
            }
            a.sync();
            b.sync();
            assert_whole(&a, file);
            assert_whole(&b, file);
        }
    }
}

/// The last good copy is older than the damaged file: its values don't pass for new ones, a newer edit in it still counts,
/// and what it lacks is no removal.
#[test]
fn a_last_good_copy_does_not_undo_what_came_after_it() {
    let (_r, a, b) = full_pair("backup");
    // A's last good copies are from T0 - 1 h: an older note, one star, no rating. The damaged files are from T0 + 1 h.
    let old = Device::new(&a.data, "old");
    old.edit_meta(T0, |m| {
        m.set_note(Path::new(ZELDA), "50%").unwrap();
        m.set_note(Path::new(TETRIS), "level 9").unwrap();
    });
    old.star(T0, TETRIS, "Tetris");
    for file in ["library.json", "favorites.json"] {
        a.damage(file, T0 + H);
        fs::copy(old.data.join(file), a.data.join(format!("{file}.bak"))).unwrap();
        a.at(&format!("{file}.bak"), T0 - H);
    }
    a.sync();
    b.sync();
    assert_whole(&a, "older copy");
    assert_whole(&b, "older copy");
    // The same with a copy that is newer than the last sync: its note is the player's latest.
    a.damage("library.json", T0 + 3 * H);
    fs::copy(old.data.join("library.json"), a.data.join("library.json.bak")).unwrap();
    a.at("library.json.bak", T0 + 2 * H);
    a.sync();
    b.sync();
    assert_eq!((b.get(ZELDA).note.as_str(), b.get(ZELDA).rating), ("50%", 5));
    assert_eq!((a.get(ZELDA).note.as_str(), a.get(ZELDA).rating), ("50%", 5));
}

const MARIO: &str = "/storage/roms/gb/Super Mario Land (World).gb";
const TWIN_TETRIS: &str = "/storage/roms/gb/Tetris 2 (World).gb";

/// The app as it runs on a device: the lists it loaded once and shows, over any number of passes.
struct Running<'a> {
    d: &'a Device,
    meta: LibraryMeta,
    favs: Favorites,
    prefs: CuratorPrefs,
}

/// What came of one round: what was applied, and how much of it the card does not hold.
type Round = (Applied, usize);

impl Device {
    fn start(&self) -> Running<'_> {
        Running { d: self, meta: self.meta(), favs: self.favs(), prefs: self.prefs() }
    }

    fn noted(&self, file: &str) -> bool {
        crate::list_guard::note(&self.data.join(file)).unwrap().is_some()
    }
}

impl Running<'_> {
    /// A round as `app_library_sync` does it; with `refuse` the card takes the first list written no more.
    fn round(&mut self, refuse: bool) -> Round {
        let out = self.d.pass();
        if !out.to_apply() {
            assert!(!refuse, "nothing to write");
            return (Applied::default(), store(&self.d.data, &self.d.root, &self.d.me, &out).unwrap());
        }
        if refuse {
            crate::fsutil::fail_next_write();
        }
        let (applied, saved) = super::apply(&out.changes, &mut self.meta, &mut self.favs, &mut self.prefs, &self.d.data);
        assert_eq!(saved.is_err(), refuse, "{saved:?}");
        (applied, store(&self.d.data, &self.d.root, &self.d.me, &out).unwrap())
    }

    /// The player adds one thing to the list in `file`, at `t`.
    fn add(&mut self, file: &str, t: u64) {
        match file {
            "library.json" => self.meta.set_note(Path::new(MARIO), "new").unwrap(),
            "favorites.json" => assert!(self.favs.toggle("gb", "Super Mario Land", Path::new(MARIO)).unwrap()),
            _ => {
                self.prefs.add_shelf("Mine", Lens::default());
                self.prefs.save_now(&self.d.data).unwrap();
            }
        }
        self.d.at(file, t);
    }

    /// The player takes Zelda's entry (or the shelf "Racing") out of the list in `file`, at `t`.
    fn remove(&mut self, file: &str, t: u64) {
        match file {
            "library.json" => self.meta.set_note(Path::new(ZELDA), "").unwrap(),
            "favorites.json" => assert!(!self.favs.toggle("gb", "Link's Awakening", Path::new(ZELDA)).unwrap()),
            _ => {
                self.prefs.shelves.retain(|s| s.name != "Racing");
                self.prefs.save_now(&self.d.data).unwrap();
            }
        }
        self.d.at(file, t);
    }

    fn has(&self, file: &str) -> [bool; 2] {
        has(&self.meta, &self.favs, &self.prefs, file)
    }
}

/// Whether the list in `file` has what `Running::remove` takes out, and what `Running::add` puts in.
fn has(meta: &LibraryMeta, favs: &Favorites, prefs: &CuratorPrefs, file: &str) -> [bool; 2] {
    match file {
        "library.json" => [ZELDA, MARIO].map(|g| !meta.get(Path::new(g)).note.is_empty()),
        "favorites.json" => [ZELDA, MARIO].map(|g| favs.contains(Path::new(g))),
        _ => ["Racing", "Mine"].map(|n| prefs.shelves.iter().any(|s| s.name == n)),
    }
}

impl Device {
    fn has(&self, file: &str) -> [bool; 2] {
        has(&self.meta(), &self.favs(), &self.prefs(), file)
    }
}

/// The card refuses the write that would have made a list whole again. The app that runs on must not take what it shows for
/// saved, whatever comes next, a second pass or a restart: nothing goes missing anywhere, the list is made whole later, and from
/// then on a removal is one.
#[test]
fn a_refused_recovery_keeps_its_guard_until_the_card_has_the_whole_list() {
    for file in LISTS {
        for restart in [false, true] {
            let (_r, a, b) = full_pair("refused");
            a.damage(file, T0 + H);
            let mut app = a.start();
            app.add(file, T0 + 2 * H);
            let when = format!("{file}, restart {restart}");
            for _ in 0..2 {
                let (applied, open) = app.round(true);
                assert!(applied.applied == 0 && applied.refused > 0 && open == applied.refused, "{when}: {applied:?} {open}");
                assert_eq!((app.has(file), a.has(file)), ([false, true], [false, true]), "{when}: shown is what is saved");
                assert!(a.noted(file), "{when}");
                assert_eq!(tombstones(&a.own_state()), Vec::<String>::new(), "{when}");
                b.sync();
                assert!(b.has(file)[0], "{when}: still on B");
                if restart {
                    app = a.start();
                }
            }
            // The card takes it.
            let (applied, open) = app.round(false);
            assert!(applied.applied > 0 && open == 0, "{when}: {applied:?} {open}");
            assert_eq!((app.has(file), a.has(file)), ([true, true], [true, true]), "{when}");
            assert!(!a.noted(file), "{when}");
            for _ in 0..2 {
                app.round(false);
                b.sync();
            }
            assert_eq!(tombstones(&a.own_state()), Vec::<String>::new(), "{when}");
            assert_eq!(b.has(file), [true, true], "{when}");
            // And a removal is a removal again.
            app.remove(file, T0 + 5 * H);
            app.round(false);
            b.sync();
            assert_eq!((a.has(file), b.has(file)), ([false, true], [false, true]), "{when}");
        }
    }
}

/// The same with lists that were never damaged: what another device set and the card here refused is not removed there.
#[test]
fn a_refused_change_is_no_removal_on_the_next_pass() {
    for file in LISTS {
        let (_r, a, b) = pair("refused-healthy");
        match file {
            "library.json" => a.edit_meta(T0, |m| m.set_note(Path::new(TETRIS), "level 9").unwrap()),
            "favorites.json" => a.star(T0, TETRIS, "Tetris"),
            _ => a.shelves(T0, &["Puzzles"]),
        }
        a.sync();
        b.start().add(file, T0 + H);
        b.sync();
        // A's own file is written later than B's change, for something else.
        a.at(file, T0 + 2 * H);
        assert!(!a.noted(file), "{file}: a whole list");
        let mut app = a.start();
        for _ in 0..2 {
            let (applied, open) = app.round(true);
            assert!(applied.refused > 0 && open > 0, "{file}: {applied:?} {open}");
            b.sync();
            assert!(b.has(file)[1] && !a.has(file)[1], "{file}");
        }
        app.round(false);
        app.round(false);
        b.sync();
        assert!(a.has(file)[1] && b.has(file)[1], "{file}");
    }
}

/// The app shows something the card once refused, and another device brings the same, and nothing else: it is saved now, not only
/// waved through.
#[test]
fn what_the_app_has_and_the_card_does_not_is_saved_when_it_comes_again() {
    for file in LISTS {
        let (_r, a, b) = pair("unsaved");
        b.start().add(file, T0);
        b.sync();
        let mut app = a.start();
        match file {
            "library.json" => app.meta.game_mut(Path::new(MARIO)).note = "new".into(),
            "favorites.json" => assert!(app.favs.set("gb", "Super Mario Land", Path::new(MARIO), true)),
            _ => {
                app.prefs.add_shelf("Mine", Lens::default());
            }
        }
        assert!(!a.has(file)[1], "{file}: only shown");
        let (applied, open) = app.round(false);
        assert!(applied.applied == 0 && applied.skipped > 0 && open == 0, "{file}: {applied:?} {open}");
        assert!(a.has(file)[1], "{file}");
        for _ in 0..2 {
            app.round(false);
            b.sync();
        }
        assert!(a.has(file)[1] && b.has(file)[1], "{file}");
    }
}

/// The card loses a list again between the app's save and the end of the pass: the own folder doesn't say that it is there.
#[test]
fn the_own_folder_says_only_what_the_card_holds_at_the_end() {
    for file in LISTS {
        let (_r, a, b) = full_pair("lost-again");
        b.start().add(file, T0 + H);
        b.sync();
        let mut app = a.start();
        let out = a.pass();
        super::apply(&out.changes, &mut app.meta, &mut app.favs, &mut app.prefs, &a.data).1.unwrap();
        assert_eq!(a.has(file), [true, true], "{file}");
        fs::write(a.data.join(file), "{\"cut").unwrap();
        fs::write(a.data.join(format!("{file}.bak")), "{\"cut").unwrap();
        assert!(store(&a.data, &a.root, &a.me, &out).unwrap() > 0, "{file}");
        let said = serde_json::to_string(&a.own_state()).unwrap();
        assert!(!said.contains("Super Mario Land") && !said.to_lowercase().contains("\"mine\""), "{file}: {said}");
        a.sync();
        a.sync();
        b.sync();
        assert_eq!((a.has(file), b.has(file)), ([true, true], [true, true]), "{file}");
    }
}

/// A last good copy that is older than what every device has, and the app saves something else before the first sync, twice, with
/// a restart and a second accident in between: the old values keep their age, the player's new ones count.
#[test]
fn an_older_copy_saved_by_the_app_never_passes_for_new() {
    for accidents in [1, 2] {
        let (_r, a, b) = full_pair("old-copy");
        let old = Device::new(&a.data, "old");
        old.edit_meta(T0, |m| {
            m.set_note(Path::new(ZELDA), "50%").unwrap();
            m.set_rating(Path::new(ZELDA), 2).unwrap();
            m.set_note(Path::new(TETRIS), "level 9").unwrap();
        });
        old.star(T0, TETRIS, "Tetris");
        old.shelves(T0, &["Racing", "Puzzles"]);
        let mut p = old.prefs();
        p.shelves[0].pinned = false;
        p.save_now(&old.data).unwrap();
        for file in LISTS {
            a.damage(file, T0 + H);
            fs::copy(old.data.join(file), a.data.join(format!("{file}.bak"))).unwrap();
            a.at(&format!("{file}.bak"), T0 - H);
        }
        for n in 0..accidents {
            let t = T0 + (2 + n) * H;
            let mut app = a.start();
            assert_eq!(app.meta.get(Path::new(ZELDA)).note, "50%");
            app.meta.set_note(Path::new(MARIO), &format!("new {n}")).unwrap();
            if n == 0 {
                app.add("favorites.json", t);
                app.add("curator.json", t);
            } else {
                app.favs.save_now().unwrap();
                app.prefs.save_now(&a.data).unwrap();
            }
            for file in LISTS {
                a.at(file, t);
                a.at(&format!("{file}.bak"), t);
                if n + 1 < accidents {
                    fs::write(a.data.join(file), "{\"cut").unwrap();
                }
            }
        }
        // The next start, and only then the first sync.
        a.start().round(false);
        b.sync();
        a.sync();
        for d in [&a, &b] {
            let z = d.get(ZELDA);
            assert_eq!((z.note.as_str(), z.rating), ("100%", 5), "{accidents}: {}", d.me);
            assert!(d.prefs().shelves.iter().all(|s| s.pinned), "{accidents}: {}", d.me);
            assert_eq!(d.get(MARIO).note, format!("new {}", accidents - 1), "{accidents}: {}", d.me);
            assert!(d.starred(ZELDA) && d.starred(TETRIS) && d.starred(MARIO), "{accidents}: {}", d.me);
            assert_eq!(d.prefs().shelves.len(), 3, "{accidents}: {}", d.me);
        }
        assert!(LISTS.iter().all(|f| !a.noted(f)));
    }
}

/// What the player changes in a list from an older copy is their latest word, also over what the other devices have.
#[test]
fn an_edit_of_an_older_copy_is_an_edit() {
    let (_r, a, b) = full_pair("old-copy-edit");
    let old = Device::new(&a.data, "old");
    old.edit_meta(T0, |m| m.set_note(Path::new(ZELDA), "50%").unwrap());
    a.damage("library.json", T0 + H);
    fs::copy(old.data.join("library.json"), a.data.join("library.json.bak")).unwrap();
    a.at("library.json.bak", T0 - H);
    a.edit_meta(T0 + 2 * H, |m| m.set_note(Path::new(ZELDA), "started over").unwrap());
    a.sync();
    b.sync();
    for d in [&a, &b] {
        assert_eq!((d.get(ZELDA).note.as_str(), d.get(ZELDA).rating), ("started over", 5), "{}", d.me);
    }
}

/// The note that says where a partial list came from is there and can't be read. Damaged: nobody knows how old what is in the
/// list is, so what the devices agreed on stays, and a gap is still no removal.
#[test]
fn a_damaged_note_makes_nothing_new_and_nothing_removed() {
    for file in LISTS {
        let (_r, a, b) = full_pair("bad-note");
        a.damage(file, T0 + H);
        let mut app = a.start();
        app.add(file, T0 + 2 * H);
        if file == "library.json" {
            app.meta.set_note(Path::new(ZELDA), "50%").unwrap();
            a.at(file, T0 + 2 * H);
        }
        fs::write(a.data.join(format!("{file}.partial")), "\0\0").unwrap();
        a.sync();
        b.sync();
        assert_eq!(tombstones(&a.own_state()), Vec::<String>::new(), "{file}");
        for d in [&a, &b] {
            assert_eq!(d.has(file), [true, true], "{file}: {}", d.me);
            assert_eq!(d.get(ZELDA).note, "100%", "{file}: {}", d.me);
        }
        assert!(!a.noted(file), "{file}");
    }
}

/// No answer about the note this time: the list is left out of the pass, its gaps and its edits both, and the next one has them.
#[test]
fn a_list_whose_note_gives_no_answer_waits_for_the_next_pass() {
    for file in LISTS {
        let (_r, a, b) = full_pair("no-answer");
        a.damage(file, T0 + H);
        a.start().add(file, T0 + 2 * H);
        let round = |fault: bool| {
            let _fault = fault.then(|| crate::list_guard::faults::no_stats(&[a.data.join(format!("{file}.partial"))]));
            let applied = a.sync().1;
            assert!(!fault || applied == Applied::default(), "{file}: {applied:?}");
        };
        round(true);
        assert_eq!((tombstones(&a.own_state()), a.has(file)), (Vec::new(), [false, true]), "{file}");
        assert!(a.noted(file), "{file}");
        b.sync();
        assert!(b.has(file)[0], "{file}");
        round(false);
        b.sync();
        assert_eq!((a.has(file), b.has(file)), ([true, true], [true, true]), "{file}");

        // A whole list with a removal in it: the same.
        a.start().remove(file, T0 + 5 * H);
        round(true);
        b.sync();
        assert_eq!((a.has(file)[0], b.has(file)[0]), (false, true), "{file}");
        round(false);
        b.sync();
        assert_eq!((a.has(file)[0], b.has(file)[0]), (false, false), "{file}");
    }
}

/// Only the file is gone and its last good copy is there, or neither gives an answer: both are no removal.
#[test]
fn a_list_of_which_only_the_copy_is_left_removes_nothing() {
    for file in LISTS {
        for save_first in [false, true] {
            let (_r, a, b) = full_pair("copy-left");
            fs::remove_file(a.data.join(file)).unwrap();
            if save_first {
                a.start().add(file, T0 + 2 * H);
            }
            a.sync();
            b.sync();
            assert!(a.has(file)[0] && b.has(file)[0], "{file}");
            assert_eq!(tombstones(&a.own_state()), Vec::<String>::new(), "{file}");
        }
        let (_r, a, b) = full_pair("no-reads");
        {
            let both = [a.data.join(file), a.data.join(format!("{file}.bak"))];
            let _fault = crate::list_guard::faults::no_reads(&both);
            let out = a.pass();
            store(&a.data, &a.root, &a.me, &out).unwrap();
        }
        b.sync();
        a.sync();
        assert_whole(&a, file);
        assert_whole(&b, file);
    }
}

/// All three lists are damaged and the card refuses only the first: that one keeps its guard, the others are whole and done.
#[test]
fn a_recovery_the_card_takes_only_in_part_guards_the_rest() {
    let (_r, a, b) = full_pair("in-part");
    for file in LISTS {
        a.damage(file, T0 + H);
    }
    let mut app = a.start();
    for file in LISTS {
        app.add(file, T0 + 2 * H);
    }
    let (applied, open) = app.round(true);
    assert!(applied.applied > 0 && applied.refused == open && !applied.library && applied.favorites && applied.shelves, "{applied:?} {open}");
    assert_eq!(LISTS.map(|f| (a.noted(f), a.has(f)[0])), [(true, false), (false, true), (false, true)]);
    // What is done is done: a star taken off now is a removal, what the refused list lacks is none.
    app.remove("favorites.json", T0 + 5 * H);
    app.round(true);
    b.sync();
    assert_eq!(LISTS.map(|f| b.has(f)), [[true, true], [false, true], [true, true]]);
    app.round(false);
    assert_eq!(LISTS.map(|f| (a.noted(f), a.has(f))), [(false, [true, true]), (false, [false, true]), (false, [true, true])]);
}

/// The same file name as [`ZELDA`] in another folder of the same system: another game with the same key.
const TWIN: &str = "/storage/roms/gb/Hacks/Legend of Zelda, The - Link's Awakening (USA, Europe) (Rev 2).gb";

/// The card refuses what would make a damaged list whole, and the player marks a second game with the same key in the list that is
/// fine. What the damaged list lacks of the first one is still missing: its guard stays, also when the key is unique again, and
/// nothing is removed on the other device.
#[test]
fn a_second_game_with_the_same_key_does_not_end_the_guard() {
    for (file, other) in [("library.json", "favorites.json"), ("favorites.json", "library.json")] {
        let (_r, a, b) = pair("twin");
        a.edit_meta(T0, |m| m.set_note(Path::new(ZELDA), "100%").unwrap());
        a.star(T0, ZELDA, "Link's Awakening");
        a.sync();
        b.sync();
        a.damage(file, T0 + H);
        let mut app = a.start();
        app.add(file, T0 + 2 * H);
        let list = a.data.join(file);
        let refused = |app: &mut Running| {
            crate::fsutil::card_refuses(&list, libc::ENOSPC);
            let out = a.pass();
            let _ = super::apply(&out.changes, &mut app.meta, &mut app.favs, &mut app.prefs, &a.data);
            let _ = store(&a.data, &a.root, &a.me, &out);
            crate::fsutil::card_works_again(&list);
            b.sync();
            assert!(a.noted(file) && !a.has(file)[0], "{file}: not back yet, so not whole");
            assert_eq!((b.has(file)[0], b.has(other)[0]), (true, true), "{file}: still on B");
        };
        let mark = |app: &mut Running, on: bool, t: u64| {
            match other {
                "favorites.json" => assert_eq!(app.favs.toggle("gb", "Hack", Path::new(TWIN)).unwrap(), on),
                _ => app.meta.set_note(Path::new(TWIN), if on { "hack" } else { "" }).unwrap(),
            }
            a.at(other, t);
        };
        refused(&mut app);
        mark(&mut app, true, T0 + 3 * H);
        refused(&mut app);
        mark(&mut app, false, T0 + 4 * H);
        refused(&mut app);
        // Marked once more, and the card takes it: the first game has its own back, the second nothing of it.
        mark(&mut app, true, T0 + 5 * H);
        app.round(false);
        assert!(!a.noted(file) && a.has(file)[0], "{file}");
        assert_eq!((a.starred(TWIN), a.get(TWIN).note.as_str()), if other == "favorites.json" { (true, "") } else { (false, "hack") }, "{file}");
        mark(&mut app, false, T0 + 6 * H);
        app.round(false);
        b.sync();
        for d in [&a, &b] {
            assert_eq!((d.get(ZELDA).note.as_str(), d.starred(ZELDA)), ("100%", true), "{file}: {}", d.me);
        }
        assert_eq!(tombstones(&a.own_state()), Vec::<String>::new(), "{file}");
    }
}

/// Both lists are damaged, and the player marks only the second game with that key: it doesn't stand in for the first one, which
/// is still on the card. Taken off again, it takes nothing of the first one along.
#[test]
fn a_game_with_the_same_key_does_not_stand_in_for_a_lost_one() {
    let (r, a, b) = pair("stand-in");
    let [first, twin] = ["gb", "Hacks/gb"].map(|d| {
        let game = r.join(d).join("Zelda.gb");
        fs::create_dir_all(game.parent().unwrap()).unwrap();
        fs::write(&game, "rom").unwrap();
        game.to_str().unwrap().to_string()
    });
    a.edit_meta(T0, |m| m.set_note(Path::new(&first), "100%").unwrap());
    a.star(T0, &first, "Zelda");
    a.sync();
    b.sync();
    for file in ["library.json", "favorites.json"] {
        a.damage(file, T0 + H);
    }
    a.star(T0 + 2 * H, &twin, "Hack");
    a.sync();
    assert_eq!((a.get(&first).note.as_str(), a.starred(&first)), ("100%", true));
    assert_eq!((a.get(&twin).note.as_str(), a.starred(&twin)), ("", true));
    a.star(T0 + 3 * H, &twin, "Hack");
    a.sync();
    b.sync();
    for d in [&a, &b] {
        assert_eq!((d.get(&first).note.as_str(), d.starred(&first), d.starred(&twin)), ("100%", true, false), "{}", d.me);
    }
}

/// Nothing is damaged. What another device set for a key two games share here was not applied here, so its absence is no removal
/// once the key is unique again.
#[test]
fn what_was_left_out_for_a_shared_key_is_not_removed_later() {
    let (_r, a, b) = pair("shared-key");
    a.edit_meta(T0, |m| m.set_note(Path::new(MARIO), "old").unwrap());
    a.star(T0, ZELDA, "Link's Awakening");
    a.sync();
    b.sync();
    a.star(T0 + H, TWIN, "Hack");
    b.edit_meta(T0 + 2 * H, |m| m.set_note(Path::new(ZELDA), "100%").unwrap());
    b.sync();
    a.sync();
    assert!(a.get(ZELDA).note.is_empty() && a.get(TWIN).note.is_empty(), "left out while two games share the key");
    a.edit_meta(T0 + 3 * H, |m| m.set_note(Path::new(MARIO), "new").unwrap());
    a.star(T0 + 3 * H, TWIN, "Hack");
    a.sync();
    b.sync();
    for d in [&a, &b] {
        assert_eq!((d.get(ZELDA).note.as_str(), d.starred(ZELDA), d.get(MARIO).note.as_str()), ("100%", true, "new"), "{}", d.me);
    }
}

/// A list from an older copy is made whole, but the card refuses its `.bak`, which keeps the old values with the time of a later
/// save. Until the `.bak` is renewed the note stays, so another accident brings nothing old back as new.
#[test]
fn a_backup_the_card_refused_does_not_pass_for_new_after_another_accident() {
    for again in [false, true] {
        let (_r, a, b) = pair("old-backup");
        a.edit_meta(T0, |m| m.set_note(Path::new(ZELDA), "100%").unwrap());
        a.sync();
        b.sync();
        let old = Device::new(&a.data, "old");
        old.edit_meta(T0, |m| m.set_note(Path::new(ZELDA), "50%").unwrap());
        a.damage("library.json", T0 + H);
        let bak = a.data.join("library.json.bak");
        fs::copy(old.data.join("library.json"), &bak).unwrap();
        a.at("library.json.bak", T0 - H);
        // The app saves something else: the old value is in both files now, with today's time.
        let mut app = a.start();
        app.add("library.json", T0 + 2 * H);
        a.at("library.json.bak", T0 + 2 * H);
        crate::fsutil::card_refuses(&bak, libc::ENOSPC);
        let out = a.pass();
        super::apply(&out.changes, &mut app.meta, &mut app.favs, &mut app.prefs, &a.data).1.unwrap();
        let stored = store(&a.data, &a.root, &a.me, &out);
        crate::fsutil::card_works_again(&bak);
        assert_eq!(a.get(ZELDA).note, "100%", "the list itself is back");
        assert!(fs::read_to_string(&bak).unwrap().contains("50%"));
        if again {
            fs::write(a.data.join("library.json"), "{\"cut").unwrap();
            app = a.start();
            assert_eq!(app.meta.get(Path::new(ZELDA)).note, "50%");
        } else {
            assert!(stored.is_err() && a.noted("library.json"), "tried again: {stored:?}");
        }
        app.round(false);
        b.sync();
        a.sync();
        for d in [&a, &b] {
            assert_eq!((d.get(ZELDA).note.as_str(), d.get(MARIO).note.as_str()), ("100%", "new"), "again {again}: {}", d.me);
        }
        assert!(!a.noted("library.json"), "again {again}");
        assert_eq!(fs::read(&bak).unwrap(), fs::read(a.data.join("library.json")).unwrap(), "again {again}");
    }
}

/// "Reset settings" on one device writes its `curator.json` anew, without the smart shelves: no other device loses them, and they
/// come back here. A reset the card refuses leaves no trace.
#[test]
fn a_reset_removes_no_smart_shelf_on_another_device() {
    let (r, a, b) = full_pair("reset");
    fs::write(a.data.join("settings.json"), r#"{"onboarded": true}"#).unwrap();
    let settings = a.data.join("settings.json");
    crate::fsutil::card_refuses(&settings, libc::ENOSPC);
    let refused = crate::backup::reset(&a.data, &r.join("backups"), 1_792_744_800, "1.2.3");
    crate::fsutil::card_works_again(&settings);
    assert!(refused.is_err() && !a.noted("curator.json"));
    assert_whole(&a, "refused reset");
    crate::backup::reset(&a.data, &r.join("backups"), 1_792_744_900, "1.2.3").unwrap();
    assert!(a.prefs().shelves.is_empty());
    let noted = a.noted("curator.json");
    a.at("curator.json", T0 + H);
    a.sync();
    b.sync();
    a.sync();
    assert_whole(&b, "after the reset");
    assert_whole(&a, "after the reset");
    assert!(noted && !a.noted("curator.json"));
}

/// The reset has emptied `curator.json` when the card refuses first the settings and then the old `curator.json` as well: the
/// shelves are gone on this device, which is no removal. After a restart and a sync both devices have them.
#[test]
fn a_reset_that_can_not_put_the_shelves_back_removes_none() {
    let (r, a, b) = full_pair("reset-half");
    let settings = a.data.join("settings.json");
    fs::write(&settings, r#"{"onboarded": true}"#).unwrap();
    assert!(!a.noted("curator.json"));
    crate::fsutil::card_refuses(&settings, libc::ENOSPC);
    crate::fsutil::card_full_after(Some((&a.data.join("curator.json"), 1)));
    let said = crate::backup::reset(&a.data, &r.join("backups"), 1_792_744_800, "1.2.3");
    crate::fsutil::card_full_after(None);
    crate::fsutil::card_works_again(&settings);
    assert!(said.is_err() && a.prefs().shelves.is_empty(), "emptied, and not put back");
    a.at("curator.json", T0 + H);
    a.sync();
    b.sync();
    a.sync();
    assert_whole(&b, "after half a reset");
    assert_whole(&a, "after half a reset");
    assert_eq!(tombstones(&a.own_state()), Vec::<String>::new());
    // Whole again, so a shelf the player removes is removed.
    assert!(!a.noted("curator.json"));
    a.start().remove("curator.json", T0 + 5 * H);
    a.sync();
    b.sync();
    assert_eq!((a.has("curator.json")[0], b.has("curator.json")[0]), (false, false));
}

/// Both lists are damaged, the player stars only the second game with that key, and the card gives no answer about the first one:
/// that is not "gone". Whether the pass asks or the look afterwards, the first one's star stays the first one's on both devices.
#[test]
fn a_game_the_card_gives_no_answer_about_is_not_gone() {
    for in_pass in [true, false] {
        let (r, a, b) = pair("no-answer-game");
        let [first, twin] = ["Original/gb", "Hacks/gb"].map(|d| {
            let game = r.join(d).join("Zelda.gb");
            fs::create_dir_all(game.parent().unwrap()).unwrap();
            fs::write(&game, "rom").unwrap();
            game.to_str().unwrap().to_string()
        });
        a.edit_meta(T0, |m| m.set_note(Path::new(&first), "100%").unwrap());
        a.star(T0, &first, "Zelda");
        a.sync();
        b.sync();
        for file in ["library.json", "favorites.json"] {
            a.damage(file, T0 + H);
        }
        let mut app = a.start();
        assert!(app.favs.toggle("gb", "Hack", Path::new(&twin)).unwrap());
        a.at("favorites.json", T0 + 2 * H);
        let list = a.data.join("favorites.json");
        let no_answer = || crate::list_guard::faults::no_stats(&[PathBuf::from(&first)]);
        let out = {
            let _fault = in_pass.then(no_answer);
            a.pass()
        };
        if !in_pass {
            crate::fsutil::card_refuses(&list, libc::ENOSPC);
        }
        let _ = super::apply(&out.changes, &mut app.meta, &mut app.favs, &mut app.prefs, &a.data);
        crate::fsutil::card_works_again(&list);
        let open = {
            let _fault = (!in_pass).then(no_answer);
            store(&a.data, &a.root, &a.me, &out).unwrap()
        };
        let guarded = a.noted("favorites.json");
        // The second star comes off again, and only that one.
        assert!(!app.favs.toggle("gb", "Hack", Path::new(&twin)).unwrap());
        a.at("favorites.json", T0 + 3 * H);
        for _ in 0..2 {
            app.round(false);
            b.sync();
        }
        for d in [&a, &b] {
            assert_eq!((d.starred(&first), d.starred(&twin), d.get(&first).note.as_str()), (true, false, "100%"), "in the pass {in_pass}: {}", d.me);
        }
        assert!(guarded && open > 0, "in the pass {in_pass}: guarded and tried again");
        assert!(!a.noted("favorites.json") && !a.noted("library.json"), "in the pass {in_pass}");
        assert_eq!(tombstones(&a.own_state()), Vec::<String>::new(), "in the pass {in_pass}");
    }
}

/// Two games of one system share a file name, one of them right in the system's folder. After an accident the other one's star
/// and note come back to it, as its record says, and not to the one a guess by the key finds; on a new device too.
#[test]
fn what_comes_back_goes_to_the_game_its_record_names() {
    let (r, mut a, mut b) = pair("right-game");
    let [first, other] = ["/storage/roms/gb/Original/Zelda.gb", "/storage/roms/gb/Zelda.gb"];
    let games = [PathBuf::from(first), PathBuf::from(other)];
    let _here = crate::list_guard::faults::games(&games);
    for d in [&mut a, &mut b] {
        d.games = games.to_vec();
        d.edit_meta(T0, |m| m.set_note(Path::new(first), "100%").unwrap());
        d.star(T0, first, "Zelda");
        d.sync();
    }
    for file in ["library.json", "favorites.json"] {
        a.damage(file, T0 + H);
    }
    for _ in 0..2 {
        a.sync();
        b.sync();
    }
    let mut c = Device::new(&r, "CCCCCCC-CCCCCCC");
    c.games = games.to_vec();
    c.sync();
    for d in [&a, &b, &c] {
        assert_eq!((d.starred(first), d.get(first).note.as_str()), (true, "100%"), "{}", d.me);
        assert_eq!((d.starred(other), d.get(other).note.as_str()), (false, ""), "{}", d.me);
    }
}

/// Nothing is damaged when another device's newer values arrive (B's from `T1`), and the card refuses only the `.bak`: it keeps
/// what they replaced, with the time of this device's last save (`T2`), later than theirs. An accident to the list then, at any
/// point, brings none of it back over them, on either device, and costs nothing the player did here.
#[test]
fn a_backup_left_behind_by_a_sync_never_passes_for_newer() {
    const T1: u64 = T0 + H;
    const T2: u64 = T0 + 2 * H;
    #[derive(Clone, Copy, Debug, PartialEq)]
    enum Then {
        /// The list is damaged right after the pass.
        Damaged,
        /// The power went before the pass wrote the own folder.
        Unfinished,
        /// The app saves something else after the accident, the `.bak` is refused once more, and the list is damaged again.
        Twice,
        /// The next pass comes first.
        Renewed,
    }
    for then in [Then::Damaged, Then::Unfinished, Then::Twice, Then::Renewed] {
        let (_r, a, b) = pair("left-behind");
        a.edit_meta(T0, |m| m.set_note(Path::new(ZELDA), "50%").unwrap());
        a.star(T0, ZELDA, "Link's Awakening");
        a.star(T0, TETRIS, "Tetris");
        a.sync();
        b.sync();
        b.edit_meta(T1, |m| m.set_note(Path::new(ZELDA), "100%").unwrap());
        b.star(T1, ZELDA, "Link's Awakening");
        a.edit_meta(T2, |m| m.set_note(Path::new(MARIO), "new").unwrap());
        a.star(T2, MARIO, "Super Mario Land");
        b.sync();
        let files = ["library.json", "favorites.json"];
        let baks = files.map(|f| a.data.join(format!("{f}.bak")));
        let refuse = |on: bool| {
            for bak in &baks {
                if on { crate::fsutil::card_refuses(bak, libc::ENOSPC) } else { crate::fsutil::card_works_again(bak) }
            }
        };
        let cut = || {
            for f in files {
                fs::write(a.data.join(f), "{\"cut").unwrap();
            }
        };
        for f in files {
            a.at(&format!("{f}.bak"), T2);
            assert!(!a.noted(f), "{then:?}: a healthy list");
        }
        let old = baks.clone().map(|bak| fs::read(bak).unwrap());
        // A round in which the card takes the lists and not their copies.
        let behind = |app: &mut Running| {
            refuse(true);
            let out = a.pass();
            super::apply(&out.changes, &mut app.meta, &mut app.favs, &mut app.prefs, &a.data).1.unwrap();
            if then != Then::Unfinished {
                let _ = store(&a.data, &a.root, &a.me, &out);
            }
            refuse(false);
        };
        let mut app = a.start();
        behind(&mut app);
        assert_eq!((a.get(ZELDA).note.as_str(), a.starred(ZELDA)), ("100%", false), "{then:?}: the lists themselves are up to date");
        assert_eq!(baks.clone().map(|bak| fs::read(bak).unwrap()), old, "{then:?}: the copies are not");
        if then == Then::Renewed {
            app.round(false);
            for (f, bak) in files.iter().zip(&baks) {
                assert_eq!(fs::read(bak).unwrap(), fs::read(a.data.join(f)).unwrap(), "{f}: renewed");
                assert!(!a.noted(f), "{f}");
            }
        }
        cut();
        app = a.start();
        if then == Then::Twice {
            assert_eq!(app.meta.get(Path::new(ZELDA)).note, "50%");
            refuse(true);
            app.meta.set_note(Path::new(TETRIS), "level 9").unwrap();
            assert!(app.favs.toggle("gb", "Tetris 2", Path::new(TWIN_TETRIS)).unwrap());
            refuse(false);
            a.at("library.json", T0 + 3 * H);
            a.at("favorites.json", T0 + 3 * H);
            behind(&mut app);
            b.sync();
            for d in [&a, &b] {
                assert_eq!((d.get(ZELDA).note.as_str(), d.get(TETRIS).note.as_str(), d.starred(ZELDA)), ("100%", "level 9", false), "{then:?}, once: {}", d.me);
            }
            cut();
            app = a.start();
        }
        for _ in 0..2 {
            app.round(false);
            b.sync();
        }
        for d in [&a, &b] {
            assert_eq!((d.get(ZELDA).note.as_str(), d.get(MARIO).note.as_str()), ("100%", "new"), "{then:?}: {}", d.me);
            assert_eq!([ZELDA, TETRIS, MARIO].map(|g| d.starred(g)), [false, true, true], "{then:?}: {}", d.me);
        }
        assert!(files.iter().all(|f| !a.noted(f)), "{then:?}");
    }
}

/// The player sets the old value again after another device's had replaced it: that is an edit, whatever the note says of the old
/// value, also when only the `.bak` is left of it.
#[test]
fn a_replaced_value_the_player_sets_again_is_an_edit() {
    for cut in [false, true] {
        let (_r, a, b) = pair("set-again");
        a.edit_meta(T0, |m| m.set_note(Path::new(ZELDA), "50%").unwrap());
        a.sync();
        b.sync();
        b.edit_meta(T0 + H, |m| m.set_note(Path::new(ZELDA), "100%").unwrap());
        b.sync();
        a.at("library.json.bak", T0);
        let bak = a.data.join("library.json.bak");
        crate::fsutil::card_refuses(&bak, libc::ENOSPC);
        let mut app = a.start();
        let out = a.pass();
        super::apply(&out.changes, &mut app.meta, &mut app.favs, &mut app.prefs, &a.data).1.unwrap();
        assert!(store(&a.data, &a.root, &a.me, &out).is_err(), "the copy is still to be renewed");
        crate::fsutil::card_works_again(&bak);
        let left = (fs::read(&bak).unwrap(), fs::metadata(&bak).unwrap().modified().unwrap());
        app.meta.set_note(Path::new(ZELDA), "50%").unwrap();
        assert_eq!(fs::read(&bak).unwrap(), left.0, "the very list that was left behind");
        assert_ne!(fs::metadata(&bak).unwrap().modified().unwrap(), left.1, "saved now, not then");
        a.at("library.json", T0 + 2 * H);
        a.at("library.json.bak", T0 + 2 * H);
        if cut {
            fs::write(a.data.join("library.json"), "{\"cut").unwrap();
            app = a.start();
        }
        for t in [T0 + 3 * H, T0 + 4 * H] {
            app.round(false);
            b.sync();
            for d in [&a, &b] {
                assert_eq!(d.get(ZELDA).note, "50%", "cut {cut}: {}", d.me);
            }
            // The next save makes a damaged list a good one again.
            app.add("library.json", t);
        }
        app.round(false);
        assert!(!a.noted("library.json"), "cut {cut}");
    }
}

/// A's healthy `library.json` got B's newer note (`T0` + 1 h) while the card refused its `.bak`: that one still says "50%", with the
/// time of A's last save (`T0` + 2 h). `apply` is how A applies the pass.
fn left_behind(name: &str, apply: impl FnOnce(&mut Running, &Outcome)) -> (crate::testutil::TestDir, Device, Device) {
    let (r, a, b) = pair(name);
    a.edit_meta(T0, |m| m.set_note(Path::new(ZELDA), "50%").unwrap());
    a.sync();
    b.sync();
    b.edit_meta(T0 + H, |m| m.set_note(Path::new(ZELDA), "100%").unwrap());
    a.edit_meta(T0 + 2 * H, |m| m.set_note(Path::new(MARIO), "new").unwrap());
    a.at("library.json.bak", T0 + 2 * H);
    b.sync();
    let bak = a.data.join("library.json.bak");
    let old = fs::read(&bak).unwrap();
    crate::fsutil::card_refuses(&bak, libc::ENOSPC);
    let out = a.pass();
    apply(&mut a.start(), &out);
    assert!(store(&a.data, &a.root, &a.me, &out).is_err(), "the copy is still to be renewed");
    crate::fsutil::card_works_again(&bak);
    assert_eq!((a.get(ZELDA).note.as_str(), fs::read(&bak).unwrap()), ("100%", old));
    (r, a, b)
}

fn apply_all(app: &mut Running, out: &Outcome) {
    super::apply(&out.changes, &mut app.meta, &mut app.favs, &mut app.prefs, &app.d.data).1.unwrap();
}

/// `library.json` was damaged and `app` started since: after two rounds both devices have B's note and A's own, and no guard is left.
fn assert_newer_note_wins(app: &mut Running, b: &Device, what: &str) {
    for _ in 0..2 {
        app.round(false);
        b.sync();
    }
    for d in [app.d, b] {
        assert_eq!((d.get(ZELDA).note.as_str(), d.get(MARIO).note.as_str()), ("100%", "new"), "{what}: {}", d.me);
    }
    assert!(!app.d.noted("library.json"), "{what}");
}

/// The player sets the old value again while the card gives no answer about the note, or doesn't take it, its `.bak` or an answer
/// about the list itself. Whatever a save said was saved is there on both devices after the list is damaged; one that was refused
/// changed nothing, and goes through once the card works again.
#[test]
fn a_replaced_value_set_again_is_saved_for_good_or_refused() {
    let (mut got, mut want) = (Vec::new(), Vec::new());
    for fault in ["note not written", "note not read", "copy not written", "list not read"] {
        for again in [false, true] {
            let (_r, a, b) = left_behind("set-again-refused", apply_all);
            let [list, bak, note] = ["library.json", "library.json.bak", "library.json.partial"].map(|f| a.data.join(f));
            let mut app = a.start();
            let mut saved = {
                let _fault = match fault {
                    "note not read" => Some(crate::list_guard::faults::no_reads(&[note.clone()])),
                    "list not read" => Some(crate::list_guard::faults::no_reads(&[list.clone()])),
                    "note not written" => {
                        crate::fsutil::card_refuses(&note, libc::ENOSPC);
                        None
                    }
                    _ => {
                        crate::fsutil::card_refuses(&bak, libc::ENOSPC);
                        None
                    }
                };
                app.meta.set_note(Path::new(ZELDA), "50%").is_ok()
            };
            crate::fsutil::card_works_again(&note);
            crate::fsutil::card_works_again(&bak);
            if again {
                app.meta.set_note(Path::new(ZELDA), "50%").unwrap();
                saved = true;
            }
            if saved {
                a.at("library.json", T0 + 3 * H);
                a.at("library.json.bak", T0 + 3 * H);
            }
            fs::write(&list, "{\"cut").unwrap();
            app = a.start();
            for _ in 0..2 {
                app.round(false);
                b.sync();
            }
            let what = format!("{fault}, again {again}, saved {saved}");
            got.push((what.clone(), [&a, &b].map(|d| d.get(ZELDA).note)));
            want.push((what, [(); 2].map(|()| if saved { "50%" } else { "100%" }.to_string())));
        }
    }
    assert_eq!(got, want);
}

/// The list itself was cut off or lost since it was read, and only the `.bak` with the replaced value is left. The player sets just
/// that value again: a save that says it was saved holds on both devices after the next accident; a refused one changed nothing,
/// and goes through once the list is there again.
#[test]
fn a_replaced_value_set_again_over_a_lost_list_is_saved_for_good_or_refused() {
    let (mut got, mut want) = (Vec::new(), Vec::new());
    for gone in [false, true] {
        for again in [false, true] {
            let (_r, a, b) = left_behind("set-again-lost", apply_all);
            let list = a.data.join("library.json");
            let whole = fs::read(&list).unwrap();
            let mut app = a.start();
            if gone {
                fs::remove_file(&list).unwrap();
            } else {
                fs::write(&list, "{\"cut").unwrap();
            }
            let mut saved = app.meta.set_note(Path::new(ZELDA), "50%").is_ok();
            assert_eq!(app.meta.get(Path::new(ZELDA)).note, if saved { "50%" } else { "100%" }, "gone {gone}: in memory as on the card");
            if again {
                fs::write(&list, &whole).unwrap();
                app.meta.set_note(Path::new(ZELDA), "50%").unwrap();
                saved = true;
            }
            if saved {
                a.at("library.json", T0 + 3 * H);
                a.at("library.json.bak", T0 + 3 * H);
            }
            fs::write(&list, "{\"cut").unwrap();
            app = a.start();
            for _ in 0..2 {
                app.round(false);
                b.sync();
            }
            let what = format!("gone {gone}, again {again}, saved {saved}");
            got.push((what.clone(), [&a, &b].map(|d| d.get(ZELDA).note)));
            want.push((what, [(); 2].map(|()| if saved { "50%" } else { "100%" }.to_string())));
        }
    }
    assert_eq!(got, want);
}

/// The list was cut off, but the `.bak` beside it is no longer the one with the replaced value: nothing old is left to be taken for
/// new, so the save goes through, and what it wrote is the player's own.
#[test]
fn a_lost_list_with_a_newer_backup_can_be_saved() {
    let (_r, a, b) = left_behind("lost-newer-copy", apply_all);
    let [list, bak] = ["library.json", "library.json.bak"].map(|f| a.data.join(f));
    let mut app = a.start();
    fs::copy(&list, &bak).unwrap();
    fs::write(&list, "{\"cut").unwrap();
    app.meta.set_note(Path::new(ZELDA), "50%").unwrap();
    a.at("library.json", T0 + 3 * H);
    a.at("library.json.bak", T0 + 3 * H);
    fs::write(&list, "{\"cut").unwrap();
    app = a.start();
    for _ in 0..2 {
        app.round(false);
        b.sync();
    }
    assert_eq!([&a, &b].map(|d| d.get(ZELDA).note), ["50%", "50%"]);
}

/// The list in `file` is cut off or `gone`, and the next round can't put it right: the card takes everything but the list itself.
fn refused_round_over_a_lost_list(app: &mut Running, file: &str, gone: bool) {
    let list = app.d.data.join(file);
    if gone {
        fs::remove_file(&list).unwrap();
    } else {
        fs::write(&list, "{\"cut").unwrap();
    }
    crate::fsutil::card_refuses(&list, libc::ENOSPC);
    let out = app.d.pass();
    let saved = super::apply(&out.changes, &mut app.meta, &mut app.favs, &mut app.prefs, &app.d.data).1;
    crate::fsutil::card_works_again(&list);
    assert!(saved.is_err(), "{file}, gone {gone}: the round wanted to save the list");
    store(&app.d.data, &app.d.root, &app.d.me, &out).unwrap();
}

/// A sync that could not save the list says nothing about the list or its `.bak`. The list was lost before that sync, and only the
/// `.bak` with the replaced value is left: the player's setting just that value again is refused and changes nothing. Once the list
/// is there again, put back or saved by the next sync, it goes through and holds on both devices after the next accident.
#[test]
fn a_refused_sync_over_a_lost_list_lets_no_replaced_value_through() {
    let (mut got, mut want) = (Vec::new(), Vec::new());
    for gone in [false, true] {
        for synced in [false, true] {
            let (_r, a, b) = left_behind("refused-sync-lost", apply_all);
            let list = a.data.join("library.json");
            let whole = fs::read(&list).unwrap();
            let mut app = a.start();
            refused_round_over_a_lost_list(&mut app, "library.json", gone);
            let refused = app.meta.set_note(Path::new(ZELDA), "50%").is_err();
            let shown = app.meta.get(Path::new(ZELDA)).note;
            if refused {
                if synced {
                    app.round(false);
                } else {
                    fs::write(&list, &whole).unwrap();
                }
                assert_eq!(a.get(ZELDA).note, "100%", "gone {gone}, synced {synced}: the list is there again");
                app.meta.set_note(Path::new(ZELDA), "50%").unwrap();
            }
            a.at("library.json", T0 + 3 * H);
            a.at("library.json.bak", T0 + 3 * H);
            fs::write(&list, "{\"cut").unwrap();
            app = a.start();
            for _ in 0..2 {
                app.round(false);
                b.sync();
            }
            let what = format!("gone {gone}, synced {synced}");
            got.push((what.clone(), refused, shown, [&a, &b].map(|d| d.get(ZELDA).note)));
            want.push((what, true, "100%".to_string(), ["50%", "50%"].map(String::from)));
        }
    }
    assert_eq!(got, want);
}

/// The same, but another `.bak` came in the old one's place after the refused sync: nothing noted is in it, so the note lets go of
/// the old one before the list is written, and what the player set holds on both devices after the next accident.
#[test]
fn a_refused_sync_over_a_lost_list_forgets_a_backup_that_is_gone() {
    let (mut got, mut want) = (Vec::new(), Vec::new());
    for gone in [false, true] {
        let (_r, a, b) = left_behind("refused-sync-newer-copy", apply_all);
        let [list, bak] = ["library.json", "library.json.bak"].map(|f| a.data.join(f));
        let whole = fs::read(&list).unwrap();
        let mut app = a.start();
        refused_round_over_a_lost_list(&mut app, "library.json", gone);
        let names_a_copy = || {
            let note = crate::list_guard::note(&list).unwrap().unwrap();
            serde_json::from_slice::<Value>(&note).unwrap().get("behind").is_some()
        };
        assert!(names_a_copy(), "gone {gone}: the old copy is still noted");
        fs::write(&bak, &whole).unwrap();
        // The card takes the note and not yet the list: what is noted by then was noted before the save.
        crate::fsutil::card_refuses(&list, libc::ENOSPC);
        assert!(app.meta.set_note(Path::new(ZELDA), "50%").is_err(), "gone {gone}");
        crate::fsutil::card_works_again(&list);
        let named = names_a_copy();
        app.meta.set_note(Path::new(ZELDA), "50%").unwrap();
        a.at("library.json", T0 + 3 * H);
        a.at("library.json.bak", T0 + 3 * H);
        fs::write(&list, "{\"cut").unwrap();
        app = a.start();
        for _ in 0..2 {
            app.round(false);
            b.sync();
        }
        got.push((gone, named, [&a, &b].map(|d| d.get(ZELDA).note)));
        want.push((gone, false, ["50%", "50%"].map(String::from)));
    }
    assert_eq!(got, want);
}

/// The same for the stars and the smart shelves: B took one away, A's `.bak` still has it, and the player puts it back.
#[test]
fn a_refused_sync_over_lost_stars_or_shelves_lets_nothing_replaced_through() {
    let (mut got, mut want) = (Vec::new(), Vec::new());
    for file in ["favorites.json", "curator.json"] {
        for gone in [false, true] {
            let (_r, a, b) = full_pair("refused-sync-others");
            let racing = a.prefs().shelves.iter().find(|s| s.name == "Racing").unwrap().clone();
            b.start().remove(file, T0 + H);
            b.sync();
            a.start().add(file, T0 + 2 * H);
            let [list, bak] = ["", ".bak"].map(|end| a.data.join(format!("{file}{end}")));
            a.at(&format!("{file}.bak"), T0 + 2 * H);
            let mut app = a.start();
            crate::fsutil::card_refuses(&bak, libc::ENOSPC);
            let out = a.pass();
            apply_all(&mut app, &out);
            assert!(store(&a.data, &a.root, &a.me, &out).is_err(), "{file}: the copy is still to be renewed");
            crate::fsutil::card_works_again(&bak);
            assert_eq!(a.has(file), [false, true], "{file}");
            let whole = fs::read(&list).unwrap();
            refused_round_over_a_lost_list(&mut app, file, gone);
            let put_back = |app: &mut Running| {
                if file == "favorites.json" {
                    return app.favs.set_saved("gb", "Link's Awakening", Path::new(ZELDA), true).map(|_| ());
                }
                app.prefs.edit(&a.data, |p| p.shelves.insert(0, racing.clone()))
            };
            let refused = put_back(&mut app).is_err();
            let shown = app.has(file);
            if refused {
                fs::write(&list, &whole).unwrap();
                put_back(&mut app).unwrap();
            }
            a.at(file, T0 + 3 * H);
            a.at(&format!("{file}.bak"), T0 + 3 * H);
            fs::write(&list, "{\"cut").unwrap();
            app = a.start();
            for _ in 0..2 {
                app.round(false);
                b.sync();
            }
            let what = format!("{file}, gone {gone}");
            got.push((what.clone(), refused, shown, [a.has(file), b.has(file)]));
            want.push((what, true, [false, true], [[true, true]; 2]));
        }
    }
    assert_eq!(got, want);
}

/// The player's own edit of the list in `file`, as the app makes it: a sticker on Mario, his star, or a shelf "Mine".
fn own_edit(app: &mut Running, file: &str) -> io::Result<()> {
    match file {
        "library.json" => app.meta.add_sticker("Mine").and_then(|id| app.meta.toggle_sticker(Path::new(MARIO), id)).map(|_| ()),
        "favorites.json" => app.favs.set_saved("gb", "Super Mario Land", Path::new(MARIO), true).map(|_| ()),
        _ => app.prefs.edit(&app.d.data, |p| p.add_shelf("Mine", Lens::default())).map(|_| ()),
    }
}

/// What the player sees of the list in `file`: the notes, stars and shelves of these tests, and what [`own_edit`] puts there.
fn shown(meta: &LibraryMeta, favs: &Favorites, prefs: &CuratorPrefs, file: &str) -> Vec<String> {
    match file {
        "library.json" => {
            let mut all: Vec<String> = [ZELDA, TETRIS, MARIO].iter().map(|g| meta.get(Path::new(g))).map(|g| format!("{}+{}", g.note, g.stickers.len())).collect();
            all.extend(meta.stickers().iter().map(|s| s.name.clone()));
            all
        }
        "favorites.json" => [ZELDA, TETRIS, MARIO].iter().filter(|g| favs.contains(Path::new(g))).map(|g| g.to_string()).collect(),
        _ => prefs.shelves.iter().map(|s| format!("{} {}", s.name, s.pinned)).collect(),
    }
}

/// A's `.bak` never got what A added while the card refused it, and another device's value replaced one there. Then the list is cut
/// off or lost while the app runs on. The `.bak` holds none of what the sync has to bring back, so nothing is replaced, or, when the
/// other device took it all away again, not even different. The next sync still saves the list, without a restart. Before it the
/// player's edits are refused and gone, also from memory: a later save has none of them.
#[test]
fn a_sync_repairs_a_lost_list_whose_backup_never_had_the_entry() {
    let (mut got, mut want) = (Vec::new(), Vec::new());
    for file in LISTS {
        // Both devices in step: every case of this list starts from a copy of this.
        let (start, first_a, first_b) = pair("backup-without-it");
        first_a.edit_meta(T0, |m| m.set_note(Path::new(TETRIS), "level 9").unwrap());
        first_a.star(T0, TETRIS, "Tetris");
        first_a.shelves(T0, &["Puzzles"]);
        first_a.sync();
        first_b.sync();
        for gone in [false, true] {
            for differs in [true, false] {
                if file == "favorites.json" && !differs {
                    // Then the list is the very `.bak` again: nothing is noted of it any more.
                    continue;
                }
                let (_r, a, b) = copy_of(&start, &first_a, &first_b, "backup-without-it-case");
                let [list, bak] = ["", ".bak"].map(|end| a.data.join(format!("{file}{end}")));
                let old = fs::read(&bak).unwrap();
                // A adds to the list; its `.bak` stays without it, and without A's play time and switch, which are never synced.
                crate::fsutil::card_refuses(&bak, libc::ENOSPC);
                let mut app = a.start();
                match file {
                    "library.json" => {
                        app.meta.record_session(Path::new(TETRIS), 600);
                        app.meta.set_note(Path::new(ZELDA), "50%").unwrap();
                    }
                    "favorites.json" => {
                        app.favs.set_saved("gb", "Link's Awakening", Path::new(ZELDA), true).unwrap();
                        app.favs.set_saved("gb", "Super Mario Land", Path::new(MARIO), true).unwrap();
                    }
                    _ => {
                        app.prefs.history = !app.prefs.history;
                        app.prefs.add_shelf("Racing", Lens::default());
                        app.prefs.save_now(&a.data).unwrap();
                    }
                }
                a.at(file, T0 + H);
                // Play history's switch as the card has it, and the player's try to turn it over.
                let confirmed = a.prefs().history;
                let switch_refused = |app: &mut Running| {
                    assert!(file != "curator.json" || app.prefs.edit(&a.data, |p| p.history = !p.history).is_err(), "{file}, gone {gone}: the switch");
                    assert_eq!(app.prefs.history, confirmed, "{file}, gone {gone}, differs {differs}: the refused switch in memory");
                };
                let sync_a = |app: &mut Running| {
                    let out = a.pass();
                    apply_all(app, &out);
                    // The `.bak` can't be renewed: an error, or nothing noted yet.
                    let _ = store(&a.data, &a.root, &a.me, &out);
                };
                sync_a(&mut app);
                b.sync();
                // B changes it, or takes it away; A has B's word and still the old `.bak`.
                let mut other = b.start();
                match (file, differs) {
                    ("library.json", true) => other.meta.set_note(Path::new(ZELDA), "100%").unwrap(),
                    ("library.json", false) => other.meta.set_note(Path::new(ZELDA), "").unwrap(),
                    ("favorites.json", _) => {
                        other.favs.set_saved("gb", "Super Mario Land", Path::new(MARIO), false).unwrap();
                    }
                    (_, true) => {
                        let racing = other.prefs.shelves.iter_mut().find(|s| s.name == "Racing").unwrap();
                        racing.pinned = false;
                        other.prefs.save_now(&b.data).unwrap();
                    }
                    (_, false) => {
                        other.prefs.shelves.retain(|s| s.name != "Racing");
                        other.prefs.save_now(&b.data).unwrap();
                    }
                }
                b.at(file, T0 + 2 * H);
                b.sync();
                sync_a(&mut app);
                let what = format!("{file}, gone {gone}, differs {differs}");
                let whole = shown(&app.meta, &app.favs, &app.prefs, file);
                assert_eq!(whole, shown(&b.meta(), &b.favs(), &b.prefs(), file), "{what}: in step");
                assert_eq!(fs::read(&bak).unwrap(), old, "{what}: the `.bak` from before");
                assert!(a.noted(file), "{what}");
                // The card works again, and the list is lost.
                crate::fsutil::card_works_again(&bak);
                if gone {
                    fs::remove_file(&list).unwrap();
                } else {
                    fs::write(&list, "{\"cut").unwrap();
                }
                switch_refused(&mut app);
                let refused = own_edit(&mut app, file).is_err();
                let after_edit = shown(&app.meta, &app.favs, &app.prefs, file);
                // A sync the card refuses asks for another one, and the player's edits stay refused.
                crate::fsutil::card_refuses(&list, libc::ENOSPC);
                let out = a.pass();
                assert!(super::apply(&out.changes, &mut app.meta, &mut app.favs, &mut app.prefs, &a.data).1.is_err(), "{what}: it wanted to save the list");
                crate::fsutil::card_works_again(&list);
                let due = store(&a.data, &a.root, &a.me, &out).unwrap() > 0;
                let refused_again = own_edit(&mut app, file).is_err();
                switch_refused(&mut app);
                let (_, open) = app.round(false);
                let on_card = shown(&a.meta(), &a.favs(), &a.prefs(), file);
                let healthy = fs::read(&list).ok().filter(|l| serde_json::from_slice::<Value>(l).is_ok());
                let repaired = healthy.is_some() && fs::read(&bak).ok() == healthy && !a.noted(file);
                got.push((what.clone(), [refused, refused_again, due, repaired], open, after_edit, on_card));
                want.push((what.clone(), [true; 4], 0, whole.clone(), whole.clone()));
                if !repaired {
                    continue;
                }
                match file {
                    "library.json" => assert_eq!(a.get(TETRIS).secs, 600, "{what}: the play time is saved again too"),
                    "curator.json" => assert_eq!((a.prefs().history, app.prefs.history), (confirmed, confirmed), "{what}: the switch too, as it was confirmed"),
                    _ => {}
                }
                // The same edit goes through now, and holds on both devices after a restart.
                own_edit(&mut app, file).unwrap();
                a.at(file, T0 + 3 * H);
                a.at(&format!("{file}.bak"), T0 + 3 * H);
                app = a.start();
                app.round(false);
                b.sync();
                let both = [&a, &b].map(|d| shown(&d.meta(), &d.favs(), &d.prefs(), file));
                assert!(both[0] == both[1] && both[0] != whole, "{what}: {both:?}");
            }
        }
    }
    assert_eq!(got, want);
}

/// The first note on a game both devices know already, and the card doesn't say how old the list is, or the `.bak` read in its
/// place: no field differs from what is merged, and still the guard stays and another pass is due, which sends the note on.
#[test]
fn a_first_note_in_a_list_of_unclear_age_is_tried_again() {
    let mut got = Vec::new();
    for cut in [false, true] {
        let (_r, a, b) = left_behind("first-note", apply_all);
        a.edit_meta(T0 + 3 * H, |m| m.set_rating(Path::new(TETRIS), 4).unwrap());
        a.sync();
        b.sync();
        assert_eq!((b.get(TETRIS).rating, b.get(TETRIS).note.as_str()), (4, ""), "synced, without a note");
        // B's next note leaves A's `.bak` behind once more, and with it a guard.
        b.edit_meta(T0 + 4 * H, |m| m.set_note(Path::new(ZELDA), "done").unwrap());
        b.sync();
        let bak = a.data.join("library.json.bak");
        let mut app = a.start();
        crate::fsutil::card_refuses(&bak, libc::ENOSPC);
        let out = a.pass();
        apply_all(&mut app, &out);
        assert!(store(&a.data, &a.root, &a.me, &out).is_err(), "the copy is still to be renewed");
        crate::fsutil::card_works_again(&bak);
        app.meta.set_note(Path::new(TETRIS), "level 9").unwrap();
        a.at("library.json", T0 + 5 * H);
        a.at("library.json.bak", T0 + 5 * H);
        if cut {
            fs::write(a.data.join("library.json"), "{\"cut").unwrap();
            app = a.start();
        }
        let file = a.data.join(if cut { "library.json.bak" } else { "library.json" });
        let guard = fs::read(a.data.join("library.json.partial")).unwrap();
        let due = {
            let _fault = crate::list_guard::faults::no_time(&file, None);
            let (applied, open) = app.round(false);
            assert_eq!(applied, Applied::default(), "cut {cut}: nothing differs");
            open > 0
        };
        let kept = fs::read(a.data.join("library.json.partial")).is_ok_and(|now| now == guard);
        // As the app does it: another pass only when this one asked for it, nothing else changed.
        if due {
            app.round(false);
        }
        b.sync();
        got.push((cut, [&a, &b].map(|d| d.get(TETRIS).note), kept, due));
        if !cut {
            assert!(!a.noted("library.json"), "the guard goes once the age is clear");
        }
    }
    assert_eq!(got, [false, true].map(|cut| (cut, [(); 2].map(|()| "level 9".to_string()), true, true)));
}

/// The card doesn't say when the `.bak` was written just as its old values are noted: they are known to be old all the same.
#[test]
fn replaced_values_are_noted_without_the_time_of_the_backup() {
    let (_r, a, b) = left_behind("noted-timeless", |app, out| {
        let _fault = crate::list_guard::faults::no_time(&app.d.data.join("library.json.bak"), None);
        apply_all(app, out);
    });
    fs::write(a.data.join("library.json"), "{\"cut").unwrap();
    assert_newer_note_wins(&mut a.start(), &b, "noted without a time");
}

/// The card doesn't say when the `.bak` was written at any one moment of the pass that reads it, or all through it: no old value
/// passes for new, and a pass that could not tell is tried again.
#[test]
fn a_backup_whose_time_can_not_be_read_keeps_its_old_values_old() {
    for nth in [Some(1), Some(2), Some(3), Some(4), None] {
        let (_r, a, b) = left_behind("read-timeless", apply_all);
        let bak = a.data.join("library.json.bak");
        fs::write(a.data.join("library.json"), "{\"cut").unwrap();
        let mut app = a.start();
        let open = {
            let _fault = crate::list_guard::faults::no_time(&bak, nth);
            app.round(false).1
        };
        b.sync();
        assert!(nth.is_some() || open > 0, "tried again");
        assert_newer_note_wins(&mut app, &b, &format!("{nth:?}"));
    }
}

/// The `.bak` itself can't be read when its old values are to be noted: the card gives no answer (then the save waits), or never
/// will (then the `.bak` is made anew). No old value passes for new after that.
#[test]
fn a_backup_that_can_not_be_read_is_not_left_with_unknown_old_values() {
    for for_good in [false, true] {
        let (_r, a, b) = pair("unread-backup");
        a.edit_meta(T0, |m| m.set_note(Path::new(ZELDA), "50%").unwrap());
        a.sync();
        b.sync();
        b.edit_meta(T0 + H, |m| m.set_note(Path::new(ZELDA), "100%").unwrap());
        a.edit_meta(T0 + 2 * H, |m| m.set_note(Path::new(MARIO), "new").unwrap());
        b.sync();
        let bak = a.data.join("library.json.bak");
        let mut app = a.start();
        let out = a.pass();
        let (applied, saved) = {
            let _fault = (!for_good).then(|| crate::list_guard::faults::no_reads(&[bak.clone()]));
            if for_good {
                fs::remove_file(&bak).unwrap();
                std::os::unix::fs::symlink("nowhere", &bak).unwrap();
            }
            super::apply(&out.changes, &mut app.meta, &mut app.favs, &mut app.prefs, &a.data)
        };
        assert_eq!((saved.is_ok(), applied.refused), (for_good, usize::from(!for_good)));
        assert_eq!(a.get(ZELDA).note, if for_good { "100%" } else { "50%" });
        assert_eq!(store(&a.data, &a.root, &a.me, &out).unwrap() > 0, !for_good, "tried again");
        app.round(false);
        fs::write(a.data.join("library.json"), "{\"cut").unwrap();
        assert_newer_note_wins(&mut a.start(), &b, &format!("for good {for_good}"));
    }
}

/// B's pin of a shelf arrived on A and only the `.bak` stayed behind. Then a reset is refused, and what it had written is put back:
/// the same old `.bak`, now with the time of today, with or without `curator.json` itself. A damaged list after that brings the old
/// pin back on neither device.
#[test]
fn a_backup_put_back_by_a_refused_reset_is_still_the_old_one() {
    let unpin = |d: &Device, name: &str, t: u64| {
        let mut p = d.prefs();
        p.shelves.iter_mut().find(|s| s.name == name).unwrap().pinned = false;
        assert!(p.save(&d.data));
        d.at("curator.json", t);
        d.at("curator.json.bak", t);
    };
    for list_back in [true, false] {
        let (r, a, b) = pair("reset-puts-back");
        a.shelves(T0, &["Puzzles", "Racing", "Sports"]);
        a.sync();
        b.sync();
        unpin(&b, "Racing", T0 + H);
        unpin(&a, "Puzzles", T0 + 2 * H);
        b.sync();
        let [list, bak, settings] = ["curator.json", "curator.json.bak", "settings.json"].map(|f| a.data.join(f));
        let old = fs::read(&bak).unwrap();
        crate::fsutil::card_refuses(&bak, libc::ENOSPC);
        let out = a.pass();
        apply_all(&mut a.start(), &out);
        assert!(store(&a.data, &a.root, &a.me, &out).is_err(), "the copy is still to be renewed");
        crate::fsutil::card_works_again(&bak);

        fs::write(&settings, r#"{"onboarded": true}"#).unwrap();
        crate::fsutil::card_refuses(&settings, libc::ENOSPC);
        crate::fsutil::card_full_after((!list_back).then_some((list.as_path(), 1)));
        let said = crate::backup::reset(&a.data, &r.join("backups"), 1_792_744_800, "1.2.3");
        crate::fsutil::card_full_after(None);
        crate::fsutil::card_works_again(&settings);
        assert!(said.is_err());
        assert_eq!((a.prefs().shelves.len(), fs::read(&bak).unwrap()), (if list_back { 3 } else { 0 }, old), "put back {list_back}");
        a.at("curator.json.bak", T0 + 3 * H);

        fs::write(&list, "{\"cut").unwrap();
        let mut app = a.start();
        for _ in 0..2 {
            app.round(false);
            b.sync();
        }
        for d in [&a, &b] {
            let mut pins: Vec<(String, bool)> = d.prefs().shelves.into_iter().map(|s| (s.name, s.pinned)).collect();
            pins.sort();
            assert_eq!(pins, [("Puzzles".into(), false), ("Racing".into(), false), ("Sports".into(), true)], "put back {list_back}: {}", d.me);
        }
        assert!(!a.noted("curator.json"), "put back {list_back}");
    }
}

/// What pocket-ui 1.0.2 does with the smart shelves: its own files, stamps, merge and changes, for a Pocket that is not updated
/// yet. It reads what it knows and writes the rest away.
mod v1_0_2 {
    use super::super::{Change, Fields, Info, Rec, Reg, Space, STATE_FILE, VERSION};
    use super::{Device, NOW};
    use crate::curator::prefs::SHELF_NAME_MAX;
    use crate::curator::sort::Order;
    use serde::{Deserialize, Serialize};
    use serde_json::Value;
    use std::collections::{BTreeMap, BTreeSet};
    use std::path::PathBuf;

    #[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
    pub struct Lens {
        #[serde(default)]
        pub picks: BTreeMap<String, Vec<String>>,
    }

    #[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
    pub struct SmartShelf {
        pub name: String,
        pub lens: Lens,
        pub pinned: bool,
        #[serde(default, skip_serializing_if = "Order::is_name")]
        pub order: Order,
    }

    #[derive(Clone, Debug, Default, Serialize, Deserialize)]
    pub struct Prefs {
        #[serde(default)]
        pub shelves: Vec<SmartShelf>,
    }

    #[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
    struct State {
        version: u32,
        #[serde(default)]
        device: String,
        #[serde(default)]
        games: BTreeMap<String, Rec>,
        #[serde(default)]
        stickers: BTreeMap<String, Rec>,
        #[serde(default)]
        shelves: BTreeMap<String, Rec>,
    }

    fn key(name: &str) -> String {
        name.to_lowercase()
    }

    fn fields(s: &SmartShelf) -> Fields {
        let mut f = Fields::new();
        f.insert("lens".into(), serde_json::to_value(&s.lens).unwrap());
        f.insert("pinned".into(), Value::Bool(s.pinned));
        if !s.order.is_name() {
            f.insert("order".into(), serde_json::to_value(s.order).unwrap());
        }
        f
    }

    fn normalize(field: &str, v: &Value) -> Option<Value> {
        match field {
            _ if v.is_null() => Some(Value::Null),
            "lens" => serde_json::from_value::<Lens>(v.clone()).ok().map(|l| serde_json::to_value(l).unwrap()),
            "pinned" => v.as_bool().map(Value::Bool),
            _ => serde_json::from_value::<Order>(v.clone()).ok().map(|o| if o.is_name() { Value::Null } else { serde_json::to_value(o).unwrap() }),
        }
    }

    fn known(field: &str) -> bool {
        matches!(field, "lens" | "pinned" | "order")
    }

    impl Device {
        pub fn old_prefs(&self) -> Prefs {
            crate::fsutil::read_json_or_backup(&self.data.join("curator.json")).unwrap_or_default()
        }

        pub fn old_edit(&self, t: u64, edit: impl FnOnce(&mut Vec<SmartShelf>)) {
            let mut p = self.old_prefs();
            edit(&mut p.shelves);
            crate::fsutil::write_json(&self.data.join("curator.json"), &p).unwrap();
            self.at("curator.json", t);
        }

        /// A whole round of the older version: pass, apply, write the own folder.
        pub fn old_sync(&self) {
            let mut prefs = self.old_prefs();
            let written = std::fs::metadata(self.data.join("curator.json")).and_then(|m| m.modified());
            let t = written.map_or(0, |t| t.duration_since(std::time::UNIX_EPOCH).unwrap().as_millis() as u64).min(NOW);
            let local: BTreeMap<String, Fields> = prefs.shelves.iter().map(|s| (key(&s.name), fields(s))).collect();
            let file = self.root.join(&self.me).join(STATE_FILE);
            let own: State = crate::fsutil::read_json_or_backup(&file).unwrap_or_default();
            let mut merged = State { version: VERSION, device: self.me.clone(), ..own.clone() };
            // stamp
            for k in local.keys().chain(own.shelves.keys()).cloned().collect::<BTreeSet<_>>() {
                let none = Fields::new();
                let lf = local.get(&k).unwrap_or(&none);
                let rec = merged.shelves.entry(k.clone()).or_default();
                for field in lf.keys().chain(rec.f.keys()).filter(|f| known(f)).cloned().collect::<BTreeSet<_>>() {
                    let lv = lf.get(&field).cloned().unwrap_or(Value::Null);
                    let Some(held) = rec.f.get(&field).map_or(Some(Value::Null), |r| normalize(&field, &r.v)) else { continue };
                    if lv != held {
                        rec.f.insert(field, Reg { v: lv, t, d: self.me.clone() });
                    }
                }
                if let Some(s) = prefs.shelves.iter().find(|s| key(&s.name) == k) {
                    rec.info.name.clone_from(&s.name);
                }
                if rec.f.is_empty() && rec.info == Info::default() {
                    merged.shelves.remove(&k);
                }
            }
            // merge
            for d in super::super::devices(&self.root, &self.me) {
                let Ok(theirs) = std::fs::read(self.root.join(d).join(STATE_FILE)) else { continue };
                let theirs: State = serde_json::from_slice(&theirs).expect("the older version reads the newer one's file");
                for (k, rec) in &theirs.shelves {
                    let e = merged.shelves.entry(k.clone()).or_default();
                    if e.info.name.is_empty() {
                        e.info.name.clone_from(&rec.info.name);
                    }
                    for (field, reg) in &rec.f {
                        if e.f.get(field).is_none_or(|cur| reg.beats(cur)) {
                            e.f.insert(field.clone(), reg.clone());
                        }
                    }
                }
            }
            // changes, then apply
            let mut changes = Vec::new();
            for (k, rec) in &merged.shelves {
                for (field, reg) in rec.f.iter().filter(|(f, _)| known(f)) {
                    let Some(to) = normalize(field, &reg.v) else { continue };
                    let from = local.get(k).and_then(|f| f.get(field)).cloned().unwrap_or(Value::Null);
                    if from != to {
                        changes.push(Change { space: Space::Shelf, key: k.clone(), field: field.clone(), from, to, path: PathBuf::new(), info: rec.info.clone(), sticker: String::new() });
                    }
                }
            }
            for c in &changes {
                let at = prefs.shelves.iter().position(|s| key(&s.name) == c.key);
                match (c.field.as_str(), at) {
                    ("lens", Some(i)) if c.to.is_null() => drop(prefs.shelves.remove(i)),
                    ("lens", _) if c.to.is_null() => {}
                    ("lens", Some(i)) => prefs.shelves[i].lens = serde_json::from_value(c.to.clone()).unwrap(),
                    ("lens", None) => {
                        let name = if c.info.name.is_empty() { &c.key } else { &c.info.name };
                        prefs.shelves.push(SmartShelf { name: name.chars().take(SHELF_NAME_MAX).collect(), lens: serde_json::from_value(c.to.clone()).unwrap(), pinned: true, order: Order::Name });
                    }
                    ("pinned", Some(i)) => prefs.shelves[i].pinned = c.to.as_bool() != Some(false),
                    ("order", Some(i)) => prefs.shelves[i].order = serde_json::from_value(c.to.clone()).unwrap_or_default(),
                    _ => {}
                }
            }
            if !changes.is_empty() {
                crate::fsutil::write_json(&self.data.join("curator.json"), &prefs).unwrap();
            }
            if merged != own {
                crate::fsutil::write_json(&file, &merged).unwrap();
            }
        }
    }
}

const CURATOR: &str = "curator.json";

fn picks(system: &str) -> Lens {
    serde_json::from_value(serde_json::json!({"picks": {"system": [system]}})).unwrap()
}

fn not(system: &str, without: &str) -> Lens {
    serde_json::from_value(serde_json::json!({"picks": {"system": [system]}, "exclude": {"family": [without]}})).unwrap()
}

impl Device {
    /// The player edits the smart shelves at `t`.
    fn edit(&self, t: u64, edit: impl FnOnce(&mut CuratorPrefs)) {
        self.prefs().edit(&self.data, edit).unwrap();
        self.at(CURATOR, t);
    }

    /// The smart shelves as the player sees them, by name.
    fn listed(&self) -> BTreeMap<String, Lens> {
        let shelves = self.prefs().shelves;
        let all: BTreeMap<String, Lens> = shelves.iter().map(|s| (s.name.clone(), s.lens.clone())).collect();
        assert_eq!(all.len(), shelves.len(), "two shelves of one name on {}: {shelves:?}", self.me);
        all
    }
}

fn shelves<const N: usize>(all: [(&str, Lens); N]) -> BTreeMap<String, Lens> {
    all.into_iter().map(|(name, lens)| (name.to_string(), lens)).collect()
}

fn rename(p: &mut CuratorPrefs, from: &str, to: &str) {
    p.shelves.iter_mut().find(|s| s.name == from).unwrap().name = to.into();
}

fn set(p: &mut CuratorPrefs, name: &str, lens: Lens) {
    p.shelves.iter_mut().find(|s| s.name == name).unwrap().lens = lens;
}

fn remove(p: &mut CuratorPrefs, name: &str) {
    let had = p.shelves.len();
    p.shelves.retain(|s| s.name != name);
    assert_eq!(p.shelves.len() + 1, had);
}

/// Three Pockets, one of them still on 1.0.2: "GBA" gets an exclusion on A. The old one never holds it, neither in its lists nor in
/// what it sends, and nothing it does (a new "GBA" of its own, edits, renames, deletions, with a clock ahead) changes or removes
/// it on the others. Shelves without exclusions follow on all three as before. Deleted on C, it is gone on A for good.
#[test]
fn a_shelf_with_exclusions_is_safe_beside_a_pocket_with_1_0_2() {
    let r = root("mixed");
    let [a, old, c] = ["AAAAAAA-AAAAAAA", "BBBBBBB-BBBBBBB", "CCCCCCC-CCCCCCC"].map(|me| Device::new(&r, me));
    let round = || {
        for _ in 0..2 {
            a.sync();
            old.old_sync();
            c.sync();
        }
    };
    let on_old = || old.old_prefs().shelves.iter().map(|s| (s.name.clone(), s.lens.picks.clone())).collect::<BTreeMap<_, _>>();
    let plain = |all: BTreeMap<String, Lens>| all.into_iter().map(|(n, l)| (n, l.picks)).collect::<BTreeMap<_, _>>();
    a.edit(T0, |p| {
        p.add_shelf("GBA", picks("gba"));
        p.add_shelf("Racing", picks("ps2"));
    });
    round();
    assert_eq!(on_old(), plain(shelves([("GBA", picks("gba")), ("Racing", picks("ps2"))])));

    a.edit(T0 + H, |p| set(p, "GBA", not("gba", "sports")));
    round();
    let want = shelves([("GBA", not("gba", "sports")), ("Racing", picks("ps2"))]);
    assert_eq!((a.listed(), c.listed()), (want.clone(), want));
    assert_eq!(on_old(), plain(shelves([("Racing", picks("ps2"))])));
    for file in [old.data.join(CURATOR), old.root.join(&old.me).join(STATE_FILE), a.data.join(CURATOR)] {
        let text = fs::read_to_string(&file).unwrap();
        assert!(!text.contains("exclude") && !text.contains("sports"), "{}: {text}", file.display());
    }

    // A "GBA" of its own, and its clock is far ahead.
    old.old_edit(T0 + 900 * H, |s| {
        s.push(v1_0_2::SmartShelf { name: "GBA".into(), lens: v1_0_2::Lens { picks: picks("gba").picks }, pinned: true, order: Default::default() });
        s.iter_mut().find(|s| s.name == "Racing").unwrap().name = "Fast".into();
    });
    round();
    let want = shelves([("Fast", picks("ps2")), ("GBA", picks("gba")), ("GBA 2", not("gba", "sports"))]);
    assert_eq!((a.listed(), c.listed()), (want.clone(), want));
    old.old_edit(T0 + 901 * H, |s| s.clear());
    round();
    let want = shelves([("GBA", not("gba", "sports"))]);
    assert_eq!((a.listed(), c.listed()), (want.clone(), want));

    c.edit(T0 + 2 * H, |p| remove(p, "GBA"));
    round();
    assert!(a.listed().is_empty() && c.listed().is_empty() && on_old().is_empty());
}

/// A Pocket goes back to 1.0.2 for a while and is updated again: the old version drops what it doesn't know from the Pocket's own
/// sync file, and the shelf is there again and sent again without the player doing anything.
#[test]
fn a_shelf_with_exclusions_outlives_a_way_back_to_1_0_2() {
    let (_r, a, b) = pair("way-back");
    a.edit(T0, |p| {
        p.add_shelf("GBA", not("gba", "sports"));
        p.add_shelf("Racing", picks("ps2"));
    });
    a.sync();
    let whole = a.own_state().lenses;
    assert!(!whole.is_empty());
    a.old_sync();
    a.old_edit(T0 + H, |s| s.iter_mut().for_each(|s| s.pinned = false));
    a.old_sync();
    assert!(a.own_state().lenses.is_empty());
    a.sync();
    b.sync();
    assert_eq!(a.own_state().lenses, whole);
    let want = shelves([("GBA", not("gba", "sports")), ("Racing", picks("ps2"))]);
    assert_eq!((a.listed(), b.listed()), (want.clone(), want));
}

/// Deleting a shelf removes the version the player saw. An edit made elsewhere before that, not synced yet, stays: also one of a
/// Pocket with 1.0.2, and also when the shelf was not deleted but got an exclusion.
#[test]
fn a_deletion_spares_an_edit_it_never_saw() {
    for turned in [false, true] {
        let (_r, a, old) = pair("unseen-edit");
        a.edit(T0, |p| { p.add_shelf("GBA", picks("gba")); });
        a.sync();
        old.old_sync();
        old.old_edit(T0 + H, |s| s[0].lens.picks = picks("snes").picks);
        a.edit(T0 + 2 * H, |p| if turned { set(p, "GBA", not("gba", "sports")) } else { remove(p, "GBA") });
        for _ in 0..2 {
            a.sync();
            old.old_sync();
        }
        let want = if turned { shelves([("GBA", picks("snes")), ("GBA 2", not("gba", "sports"))]) } else { shelves([("GBA", picks("snes"))]) };
        assert_eq!(a.listed(), want);
        assert_eq!(old.old_prefs().shelves.len(), 1);
        // Seen now, it goes everywhere.
        a.edit(T0 + 3 * H, |p| remove(p, "GBA"));
        a.sync();
        old.old_sync();
        a.sync();
        assert!(old.old_prefs().shelves.is_empty());
        assert_eq!(a.listed().len(), usize::from(turned));
    }
}

/// A list that lost a shelf without the player removing it (a file put back by hand, an older tool) deletes it nowhere.
#[test]
fn a_shelf_nobody_removed_comes_back() {
    let (_r, a, old) = pair("ghost");
    a.edit(T0, |p| {
        p.add_shelf("GBA", picks("gba"));
        p.add_shelf("SNES", not("snes", "sports"));
    });
    a.sync();
    old.old_sync();
    let want = a.listed();
    for file in [CURATOR, "curator.json.bak", store::FILE, "smart-shelves.json.bak"] {
        fs::write(a.data.join(file), "{}").unwrap();
    }
    a.at(CURATOR, T0 + H);
    assert!(a.listed().is_empty());
    a.sync();
    old.old_sync();
    assert_eq!(a.listed(), want);
    assert_eq!(old.old_prefs().shelves.len(), 1);
    assert_eq!(tombstones(&a.own_state()), Vec::<String>::new());
}

/// Two Pockets change the same shelf with an exclusion, neither having seen the other: both versions are there on both, whoever
/// syncs first and whatever the clocks say. One deletes it, the other had changed it: the changed one stays. What a player
/// deletes after seeing it is gone.
#[test]
fn two_edits_made_apart_are_two_shelves_and_neither_is_lost() {
    for (first, ahead) in [(0, 0), (1, 0), (0, 500 * H), (1, 500 * H)] {
        let (_r, a, b) = pair("apart");
        let both = [&a, &b];
        let settle = || (0..3).for_each(|i| drop(both[(first + i) % 2].sync()));
        a.edit(T0, |p| { p.add_shelf("GBA", not("gba", "sports")); });
        a.sync();
        b.sync();
        a.edit(T0 + ahead, |p| set(p, "GBA", not("gba", "racing")));
        b.edit(T0 + H, |p| set(p, "GBA", not("gba", "puzzle")));
        settle();
        assert_eq!(a.listed(), b.listed());
        let filters = |d: &Device| d.listed().into_values().map(|l| serde_json::to_string(&l).unwrap()).collect::<BTreeSet<_>>();
        assert_eq!(filters(&a), [not("gba", "racing"), not("gba", "puzzle")].map(|l| serde_json::to_string(&l).unwrap()).into());
        // A deletes both; B renamed one of them meanwhile.
        a.edit(T0 + 2 * H, |p| p.shelves.clear());
        b.edit(T0 + 2 * H, |p| rename(p, "GBA 2", "Mine"));
        settle();
        assert_eq!((a.listed().into_keys().collect::<Vec<_>>(), a.listed()), (vec!["Mine".to_string()], b.listed()));
        b.edit(T0 + 3 * H, |p| p.shelves.clear());
        settle();
        assert!(a.listed().is_empty() && b.listed().is_empty());
    }
}

/// Two updated Pockets change the filters of a shelf without exclusions apart. The later one keeps the name, the other's filters stay
/// as a shelf of their own, the same one on both, and stay deleted once deleted. An edit of what a player had seen, also over several
/// steps, makes no second shelf.
#[test]
fn filters_replaced_unseen_stay_as_a_shelf_of_their_own() {
    let (_r, a, b) = pair("rescue");
    let settle = || (0..2).for_each(|_| [&a, &b].iter().for_each(|d| drop(d.sync())));
    a.edit(T0, |p| { p.add_shelf("GBA", picks("gba")); });
    settle();
    a.edit(T0 + H, |p| set(p, "GBA", picks("snes")));
    a.sync();
    a.edit(T0 + 2 * H, |p| set(p, "GBA", picks("ps2")));
    settle();
    assert_eq!((a.listed(), b.listed()), (shelves([("GBA", picks("ps2"))]), shelves([("GBA", picks("ps2"))])));

    b.edit(T0 + 3 * H, |p| set(p, "GBA", picks("psp")));
    a.edit(T0 + 4 * H, |p| set(p, "GBA", picks("nds")));
    settle();
    let want = shelves([("GBA", picks("nds")), ("GBA 2", picks("psp"))]);
    assert_eq!((a.listed(), b.listed()), (want.clone(), want));
    b.edit(T0 + 5 * H, |p| remove(p, "GBA 2"));
    settle();
    settle();
    assert_eq!((a.listed(), b.listed()), (shelves([("GBA", picks("nds"))]), shelves([("GBA", picks("nds"))])));
}

/// The power goes after B's value was saved here and before the own folder was written. It keeps B's time: what C set later, unseen
/// here, wins as it would have.
#[test]
fn a_power_cut_after_the_lists_were_saved_makes_nothing_new() {
    let r = root("cut-before-store");
    let [a, b, c] = ["AAAAAAA-AAAAAAA", "BBBBBBB-BBBBBBB", "CCCCCCC-CCCCCCC"].map(|me| Device::new(&r, me));
    b.edit(T0, |p| { p.add_shelf("GBA", picks("gba")); });
    b.edit_meta(T0, |m| m.set_note(Path::new(ZELDA), "from B").unwrap());
    [&b, &a, &c].iter().for_each(|d| drop(d.sync()));
    b.edit(T0 + H, |p| set(p, "GBA", picks("snes")));
    b.edit_meta(T0 + H, |m| m.set_note(Path::new(ZELDA), "from B again").unwrap());
    b.sync();
    // A has the values in its lists, and nothing of that in its folder.
    let out = a.pass();
    a.apply(&out);
    a.at(CURATOR, T0 + 3 * H);
    a.at("library.json", T0 + 3 * H);
    // C had B's and changed them.
    c.sync();
    c.edit(T0 + 2 * H, |p| set(p, "GBA", picks("ps2")));
    c.edit_meta(T0 + 2 * H, |m| m.set_note(Path::new(ZELDA), "from C").unwrap());
    c.sync();
    a.sync();
    c.sync();
    for d in [&a, &c] {
        assert_eq!((d.listed(), d.get(ZELDA).note.as_str()), (shelves([("GBA", picks("ps2"))]), "from C"), "on {}", d.me);
    }
    assert!(!a.data.join(PENDING_FILE).exists(), "nothing is left to note");
}

/// A save the card refused halfway is in no sync, also while its first half can't be put back; the next good save is. A sync the card
/// refuses leaves shelves with and without exclusions as they were, and is done again.
#[test]
fn a_refused_save_of_the_shelves_never_reaches_another_device() {
    let (_r, a, b) = pair("refused-shelves");
    a.edit(T0, |p| { p.add_shelf("SNES", not("snes", "sports")); });
    a.edit(T0, |p| { p.add_shelf("GBA", picks("gba")); });
    a.sync();
    b.sync();
    let before = b.listed();
    let mut app = a.prefs();
    let note = a.data.join("curator.json.partial");
    fs::create_dir(&note).unwrap();
    crate::fsutil::card_full_after(Some((&a.data.join(store::FILE), 1)));
    assert!(app.edit(&a.data, |p| set(p, "GBA", not("gba", "sports"))).is_err());
    fs::remove_dir(&note).unwrap();
    let out = a.pass();
    assert!(!out.changes.iter().any(|c| list_of(c.space, &c.field) == 2) && out.unclear[2]);
    assert!(store(&a.data, &a.root, &a.me, &out).unwrap() > 0, "looked at again");
    b.sync();
    assert_eq!(b.listed(), before);
    crate::fsutil::card_full_after(None);
    app.edit(&a.data, |p| set(p, "SNES", not("snes", "racing"))).unwrap();
    a.sync();
    b.sync();
    let want = shelves([("GBA", picks("gba")), ("SNES", not("snes", "racing"))]);
    assert_eq!((a.listed(), b.listed()), (want.clone(), want));

    a.edit(T0 + H, |p| set(p, "GBA", not("gba", "sports")));
    a.sync();
    let before = b.listed();
    let mut app = b.start();
    let (applied, open) = app.round(true);
    assert!(applied.refused > 0 && open > 0);
    assert_eq!(b.listed(), before);
    assert_eq!(app.prefs.shelves, b.prefs().shelves);
    app.round(false);
    assert_eq!((b.listed(), app.prefs.shelves.len()), (a.listed(), 2));
}

/// Shelves whose names are one to the sync, or longer than another device takes, stay as they are here and there until the player
/// renames them: they made each other disappear before.
#[test]
fn shelves_the_sync_can_not_tell_apart_stay_where_they_are() {
    let (_r, a, b) = pair("twins");
    let long = "x".repeat(SHELF_NAME_MAX);
    let too_long = format!("{long} 2");
    a.old_edit(T0, |s| {
        for name in ["Ära", "ära", &long, &too_long] {
            s.push(v1_0_2::SmartShelf { name: name.into(), lens: v1_0_2::Lens::default(), pinned: true, order: Default::default() });
        }
    });
    let had = a.prefs().shelves;
    for _ in 0..2 {
        a.sync();
        b.sync();
    }
    assert_eq!((a.prefs().shelves, b.listed().into_keys().collect::<Vec<_>>()), (had, vec![long.clone()]));
    a.edit(T0 + H, |p| {
        rename(p, "ära", "Era");
        rename(p, &too_long, "Short");
    });
    a.sync();
    b.sync();
    assert_eq!(b.listed().into_keys().collect::<Vec<_>>(), ["Era".to_string(), "Short".into(), long, "Ära".into()]);
}

/// Another Pocket's filters replaced the ones here, and those can't be saved as a shelf of their own because the card doesn't give
/// `smart-shelves.json`: then the ones here stay in place, until both can be saved.
#[test]
fn filters_are_replaced_only_once_the_ones_here_are_saved() {
    let (_r, a, b) = pair("rescue-unread");
    a.edit(T0, |p| {
        p.add_shelf("GBA", picks("gba"));
        p.add_shelf("Calm", not("gba", "sports"));
    });
    a.sync();
    b.sync();
    a.edit(T0 + H, |p| set(p, "GBA", picks("snes")));
    b.edit(T0 + 2 * H, |p| set(p, "GBA", picks("nds")));
    b.sync();
    let mut app = a.start();
    let (had, file) = (a.listed(), a.data.join(store::FILE));
    for _ in 0..2 {
        let out = a.pass();
        let fault = crate::fsutil::no_answer::reads(&[file.clone(), crate::fsutil::backup_path(&file)]);
        let (_, saved) = super::apply(&out.changes, &mut app.meta, &mut app.favs, &mut app.prefs, &a.data);
        drop(fault);
        assert!(saved.is_err());
        assert_eq!((a.listed(), app.prefs.shelves.len()), (had.clone(), 2));
        assert!(super::store(&a.data, &a.root, &a.me, &out).unwrap() > 0, "looked at again");
    }
    app.round(false);
    b.sync();
    let want = shelves([("Calm", not("gba", "sports")), ("GBA", picks("nds")), ("GBA 2", picks("snes"))]);
    assert_eq!((a.listed(), b.listed()), (want.clone(), want));
}

/// A shelf without exclusions is deleted on A, which then runs 1.0.2 for a while. C was off all the time and still has the shelf: it
/// goes there too, and comes back nowhere under another name.
#[test]
fn a_deleted_shelf_stays_deleted_after_a_way_back_to_1_0_2() {
    let (_r, a, c) = pair("deleted-way-back");
    a.edit(T0, |p| { p.add_shelf("GBA", picks("gba")); });
    a.sync();
    c.sync();
    a.edit(T0 + H, |p| remove(p, "GBA"));
    a.sync();
    a.old_edit(T0 + 2 * H, |s| s.push(v1_0_2::SmartShelf { name: "Old".into(), lens: v1_0_2::Lens::default(), pinned: true, order: Default::default() }));
    a.old_sync();
    assert!(a.own_state().lenses.is_empty(), "the older version dropped the marks from the folder");
    a.sync();
    for _ in 0..2 {
        c.sync();
        a.sync();
    }
    assert_eq!((a.listed(), c.listed()), (shelves([("Old", Lens::default())]), shelves([("Old", Lens::default())])));
}

/// A shelf is deleted on 1.0.2 after its filters were changed on C, which that Pocket had not seen: the changed filters stay as a
/// shelf of their own, whether C had sent them already or not. An older version had them in its list and deletes them then: gone.
#[test]
fn a_deletion_on_1_0_2_spares_filters_it_never_had() {
    for sent in [false, true] {
        let (_r, c, old) = pair("old-deletes-unseen");
        c.edit(T0, |p| { p.add_shelf("GBA", picks("gba")); });
        c.sync();
        old.old_sync();
        c.sync();
        c.edit(T0 + H, |p| set(p, "GBA", picks("snes")));
        if sent {
            c.sync();
        }
        old.old_edit(T0 + 2 * H, |s| s.clear());
        for _ in 0..2 {
            old.old_sync();
            c.sync();
        }
        assert_eq!(c.listed(), shelves([("GBA", picks("snes"))]), "sent: {sent}");
        assert!(old.old_prefs().shelves.is_empty());
    }
    // Changed there instead, and the card here refuses the shelf at first: then it is made later.
    let (_r, c, old) = pair("old-edits-unseen");
    c.edit(T0, |p| { p.add_shelf("GBA", picks("gba")); });
    c.sync();
    old.old_sync();
    c.sync();
    c.edit(T0 + H, |p| set(p, "GBA", picks("snes")));
    old.old_edit(T0 + 2 * H, |s| s[0].lens.picks = picks("nds").picks);
    old.old_sync();
    let mut app = c.start();
    app.round(true);
    app.round(true);
    app.round(false);
    old.old_sync();
    assert_eq!(c.listed(), shelves([("GBA", picks("nds")), ("GBA 2", picks("snes"))]));
    assert_eq!(old.old_prefs().shelves.len(), 1);
    let (_r, c, old) = pair("old-deletes-seen");
    c.edit(T0, |p| { p.add_shelf("GBA", picks("gba")); });
    c.sync();
    old.old_sync();
    c.sync();
    old.old_edit(T0 + 2 * H, |s| s.clear());
    for _ in 0..2 {
        old.old_sync();
        c.sync();
    }
    assert!(c.listed().is_empty(), "{:?}", c.listed());
}

/// The card refuses the note of what the other devices bring: nothing of it is taken in, so a power cut can't make it an edit of this
/// player, newer than what a third device set. The next pass that can note it brings it.
#[test]
fn nothing_is_taken_in_without_its_note() {
    let (_r, a, b) = pair("no-note");
    b.edit(T0, |p| { p.add_shelf("GBA", picks("gba")); });
    b.edit_meta(T0, |m| m.set_note(Path::new(ZELDA), "from B").unwrap());
    b.sync();
    crate::fsutil::card_full_after(Some((&a.data.join(PENDING_FILE), 0)));
    for _ in 0..2 {
        let out = a.pass();
        assert!(out.changes.is_empty() && out.problems.iter().any(|p| p.contains(PENDING_FILE)), "{out:?}");
        a.apply(&out);
        assert!(store(&a.data, &a.root, &a.me, &out).unwrap() > 0, "looked at again");
        assert!(a.listed().is_empty() && a.get(ZELDA).note.is_empty());
        assert_eq!(tombstones(&a.own_state()), Vec::<String>::new());
    }
    crate::fsutil::card_full_after(None);
    a.sync();
    b.sync();
    for d in [&a, &b] {
        assert_eq!((d.listed(), d.get(ZELDA).note.as_str()), (shelves([("GBA", picks("gba"))]), "from B"));
    }
}

/// The app runs on: a shelf that came from another Pocket is renamed from the browser, then deleted, with no restart in between. It
/// is gone there too, under both names.
#[test]
fn a_shelf_renamed_and_then_deleted_is_gone_everywhere() {
    let (_r, a, b) = pair("renamed-deleted");
    b.edit(T0, |p| { p.add_shelf("GBA", picks("gba")); });
    b.sync();
    let mut app = a.start();
    app.round(false);
    rename(&mut app.prefs, "GBA", "Mine");
    app.prefs.save_shelves(&a.data).unwrap();
    a.at(CURATOR, T0 + H);
    app.round(false);
    b.sync();
    assert_eq!(b.listed(), shelves([("Mine", picks("gba"))]));
    app.prefs.shelves.clear();
    app.prefs.save_shelves(&a.data).unwrap();
    a.at(CURATOR, T0 + 2 * H);
    app.round(false);
    b.sync();
    app.round(false);
    assert!(b.listed().is_empty() && app.prefs.shelves.is_empty() && a.listed().is_empty());
}
