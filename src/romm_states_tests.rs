//! RomM Continue sync against a RomM of its own (in memory, RomM 5.4's rules for states as tried on a real one: one file
//! per name and game, the emulator kept as sent, labels put on afterwards), with a few Pockets' folders.

use super::*;
use crate::romm::{Answer, Net};
use crate::romm_saves::Gate;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

const ROM: u64 = 7;
const NOW: u64 = 1_796_000_000; // 2026-11
const SAVE: &[u8] = b"golden sun battery save, chapter 3";

#[derive(Clone)]
struct Row {
    id: u64,
    rom: u64,
    file_name: String,
    emulator: Option<String>,
    bytes: Vec<u8>,
    updated: u64,
    labels: Vec<String>,
    /// A size RomM says that isn't the file's (a huge one, for the size guard).
    said_size: Option<u64>,
}

#[derive(Default)]
struct Romm {
    rows: Mutex<Vec<Row>>,
    next: AtomicU64,
    clock: AtomicU64,
    offline: AtomicBool,
    /// The next download breaks off half way.
    cut: AtomicBool,
    /// The next download's bytes are other than RomM's.
    garbled: AtomicBool,
    /// Labels can't be put on (the bytes go up all the same).
    no_labels: AtomicBool,
    /// An older RomM: `/api/states` answers this status (404, 405).
    no_states: AtomicU64,
    /// An older RomM: `/api/states/{id}/labels` answers this status.
    no_state_labels: AtomicU64,
    uploads: AtomicU64,
    downloads: AtomicU64,
    /// Closed by the next download (a game starts while it runs).
    gate_on_fetch: Mutex<Option<std::sync::Arc<Gate>>>,
}

fn query<'a>(url: &'a str, key: &str) -> Option<&'a str> {
    url.split_once('?')?.1.split('&').find_map(|kv| kv.strip_prefix(key)?.strip_prefix('='))
}

fn iso(t: u64) -> String {
    let (y, m, d) = crate::civil_date::civil((t / 86_400) as i64);
    let s = t % 86_400;
    format!("{y:04}-{m:02}-{d:02}T{:02}:{:02}:{:02}.123456+00:00", s / 3600, s / 60 % 60, s % 60)
}

impl Romm {
    fn json(r: &Row) -> serde_json::Value {
        serde_json::json!({
            "id": r.id, "rom_id": r.rom, "user_id": 1, "file_name": r.file_name, "file_size_bytes": r.said_size.unwrap_or(r.bytes.len() as u64),
            "updated_at": iso(r.updated), "created_at": iso(r.updated), "emulator": r.emulator, "core": null,
            "missing_from_fs": false, "labels": r.labels, "screenshot": null,
        })
    }

    /// Another program's state of the game (RomM's player in the browser): no pocket-ui labels.
    fn add_foreign(&self, file_name: &str, emulator: &str, bytes: &[u8]) {
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let updated = NOW + 5_000;
        self.rows.lock().unwrap().push(Row { id, rom: ROM, file_name: file_name.into(), emulator: Some(emulator.into()), bytes: bytes.to_vec(), updated, labels: Vec::new(), said_size: None });
    }

    fn row(&self, core: &str) -> Option<Row> {
        self.rows.lock().unwrap().iter().find(|r| r.file_name == file_name(core)).cloned()
    }
}

impl Net for Romm {
    fn call(&self, method: &str, url: &str, token: Option<&str>, json: Option<&str>) -> Answer {
        if self.offline.load(Ordering::Relaxed) {
            return Answer::none();
        }
        assert_eq!(token, Some("tok"), "every call carries the token");
        let path = url.trim_start_matches("http://romm").split('?').next().unwrap();
        let ok = |v: serde_json::Value| Answer { status: 200, body: v.to_string().into_bytes() };
        match (method, path) {
            ("GET", "/api/states") => {
                let rom: u64 = query(url, "rom_id").unwrap().parse().unwrap();
                ok(serde_json::Value::Array(self.rows.lock().unwrap().iter().filter(|r| r.rom == rom).map(Self::json).collect()))
            }
            ("PUT", p) if p.starts_with("/api/states/") && p.ends_with("/labels") => {
                if self.no_labels.load(Ordering::Relaxed) {
                    return Answer { status: 500, body: Vec::new() };
                }
                if let n @ 1.. = self.no_state_labels.load(Ordering::Relaxed) {
                    return Answer { status: n as u16, body: br#"{"detail":"Not Found"}"#.to_vec() };
                }
                let id: u64 = p["/api/states/".len()..p.len() - "/labels".len()].parse().unwrap();
                let v: serde_json::Value = serde_json::from_str(json.unwrap()).unwrap();
                let labels = v["labels"].as_array().unwrap().iter().map(|l| l.as_str().unwrap().to_string()).collect();
                let mut rows = self.rows.lock().unwrap();
                let r = rows.iter_mut().find(|r| r.id == id).unwrap();
                r.labels = labels;
                ok(Self::json(r))
            }
            _ => Answer { status: 404, body: Vec::new() },
        }
    }

    fn fetch(&self, url: &str, token: &str, part: &Path, size: u64, stop: &AtomicBool, _progress: &(dyn Fn(u64) + Sync)) -> Fetched {
        if self.offline.load(Ordering::Relaxed) {
            return Fetched::Unreachable;
        }
        assert_eq!(token, "tok");
        if stop.load(Ordering::Relaxed) {
            return Fetched::Stopped;
        }
        self.downloads.fetch_add(1, Ordering::Relaxed);
        if let Some(g) = self.gate_on_fetch.lock().unwrap().take() {
            g.close();
        }
        let path = url.trim_start_matches("http://romm");
        let id: u64 = path.trim_start_matches("/api/states/").trim_end_matches("/content").parse().unwrap();
        let Some(r) = self.rows.lock().unwrap().iter().find(|r| r.id == id).cloned() else { return Fetched::Status(404) };
        let mut bytes = r.bytes.clone();
        if self.garbled.swap(false, Ordering::Relaxed) {
            let n = bytes.len() - 1;
            bytes[n] ^= 0xff;
        }
        // A range request: the part grows from where it is.
        let have = std::fs::metadata(part).map_or(0, |m| m.len()) as usize;
        let mut end = bytes.len();
        let cut = self.cut.swap(false, Ordering::Relaxed);
        if cut {
            end = bytes.len() / 2;
        }
        assert!(size == 0 || bytes.len() as u64 <= size);
        let mut f = std::fs::OpenOptions::new().create(true).append(true).open(part).unwrap();
        std::io::Write::write_all(&mut f, &bytes[have.min(end)..end]).unwrap();
        if cut { Fetched::Broke } else { Fetched::Done }
    }

    fn upload(&self, url: &str, token: &str, field: &str, name: &str, file: &Path) -> Answer {
        if self.offline.load(Ordering::Relaxed) {
            return Answer::none();
        }
        assert_eq!((token, field), ("tok", "stateFile"));
        self.uploads.fetch_add(1, Ordering::Relaxed);
        if let n @ 1.. = self.no_states.load(Ordering::Relaxed) {
            return Answer { status: n as u16, body: br#"{"detail":"Not Found"}"#.to_vec() };
        }
        let rom: u64 = query(url, "rom_id").unwrap().parse().unwrap();
        let emulator = query(url, "emulator").map(str::to_string);
        let bytes = std::fs::read(file).unwrap();
        let updated = NOW + self.clock.fetch_add(10, Ordering::Relaxed);
        let mut rows = self.rows.lock().unwrap();
        // RomM 5.4: a state of the same name and game is updated in place (its labels stay until they are put anew).
        if let Some(r) = rows.iter_mut().find(|r| r.rom == rom && r.file_name == name) {
            r.bytes = bytes;
            r.emulator = emulator;
            r.updated = updated;
            return Answer { status: 200, body: Self::json(r).to_string().into_bytes() };
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let r = Row { id, rom, file_name: name.into(), emulator, bytes, updated, labels: Vec::new(), said_size: None };
        let body = Self::json(&r).to_string().into_bytes();
        rows.push(r);
        Answer { status: 200, body }
    }
}

/// One Pocket: its data folder, its states folder and the game's file.
struct Pocket {
    dir: tempfile::TempDir,
    data: PathBuf,
    gate: std::sync::Arc<Gate>,
    /// The Pocket keeps its moments' maker beside them (Android, DS, Game Boy Advance), else in the recent games.
    beside: bool,
}

impl Pocket {
    fn new(beside: bool) -> Pocket {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let rom = dir.path().join("roms/gba/Golden Sun.gba");
        std::fs::create_dir_all(rom.parent().unwrap()).unwrap();
        std::fs::write(&rom, b"the same cartridge on every Pocket").unwrap();
        Pocket { dir, data, gate: Default::default(), beside }
    }

    fn moments(&self, core: &str) -> Moments {
        let legacy = self.dir.path().join("states/gba/Golden Sun");
        Moments { base: crate::frozen_phone::namespace(&legacy, core), rom: self.dir.path().join("roms/gba/Golden Sun.gba"), mark_beside: self.beside }
    }

    fn auto(&self, core: &str) -> PathBuf {
        self.moments(core).auto()
    }

    /// Quit after playing with `core`: the Continue is the moment `raw`, written at `time`.
    fn quit(&self, core: &str, raw: &[u8], time: u64) {
        let auto = self.auto(core);
        std::fs::create_dir_all(auto.parent().unwrap()).unwrap();
        crate::state_file::write(&auto, raw).unwrap();
        set_time(&auto, time);
        if self.beside {
            crate::frozen_phone::write_mark(&self.moments(core).base, &self.mark(core));
        }
    }

    fn mark(&self, core: &str) -> Mark {
        Mark::new(EMULATOR, core, &self.moments(core).rom, None).unwrap()
    }

    fn ctx<'a>(&'a self, romm: &'a Romm, wanted: &'a dyn Fn() -> bool) -> Ctx<'a> {
        Ctx { net: romm, server: "http://romm", token: "tok", device_id: Some("dev"), data_dir: &self.data, emulator: "pocket-ui", wanted, gate: &self.gate }
    }

    /// After a session of `core` that began at `started`: its Continue goes up (the save with it on RomM, `on_romm`).
    fn after_game(&self, romm: &Romm, core: &str, started: u64, save: &[u8], on_romm: bool) -> Up {
        note_session(&self.data, ROM, core, &self.moments(core), started);
        let yes = || true;
        send_pending(&self.ctx(romm, &yes), ROM, &|c| Some(self.moments(c)), &save_word(Some(save)), on_romm)
    }

    /// Before a start with `core` (`recents`: the recent games' mark of the Continue here).
    fn start(&self, romm: &Romm, core: &str, recents: Option<&Mark>, save: &[u8]) -> Down {
        let yes = || true;
        before_start(&self.ctx(romm, &yes), ROM, core, &self.moments(core), recents, &save_word(Some(save)), &AtomicBool::new(false))
    }

    fn continue_bytes(&self, core: &str) -> Option<Vec<u8>> {
        std::fs::read(self.auto(core)).ok()
    }

    fn previous_quit(&self, core: &str) -> Option<Vec<u8>> {
        crate::state_file::read(&crate::slots::prev_path(&self.auto(core))).ok()
    }

    /// Every file in the game's states folder: what a failed sync must leave as it was.
    fn files(&self) -> Vec<(PathBuf, Vec<u8>)> {
        let mut out = Vec::new();
        let mut dirs = vec![self.dir.path().join("states")];
        while let Some(d) = dirs.pop() {
            for e in std::fs::read_dir(&d).into_iter().flatten().flatten() {
                if e.path().is_dir() {
                    dirs.push(e.path());
                } else {
                    out.push((e.path(), std::fs::read(e.path()).unwrap()));
                }
            }
        }
        out.sort();
        out
    }
}

fn set_time(path: &Path, t: u64) {
    std::fs::File::options().write(true).open(path).unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(t)).unwrap();
}

/// `raw` as pocket-core keeps a Continue on the card.
fn encoded(raw: &[u8]) -> Vec<u8> {
    let d = tempfile::tempdir().unwrap();
    let p = d.path().join("x.pstate.auto.z");
    crate::state_file::write(&p, raw).unwrap();
    std::fs::read(p).unwrap()
}

/// A moment as a core would serialize it.
fn moment(tag: &str) -> Vec<u8> {
    let mut raw = format!("gpSP moment {tag} ").into_bytes();
    raw.extend((0..64 * 1024u32).map(|i| (i % 251) as u8));
    raw
}

#[test]
fn a_continue_reaches_the_other_pocket_with_the_same_core_byte_for_byte() {
    for beside in [true, false] {
        let romm = Romm::default();
        let (a, b) = (Pocket::new(beside), Pocket::new(beside));
        a.quit("gpsp", &moment("A"), NOW + 100);
        assert_eq!(a.after_game(&romm, "gpsp", NOW, SAVE, true), Up::Sent);
        let on_romm = romm.row("gpsp").expect("the Continue is on RomM");
        assert_eq!(on_romm.emulator.as_deref(), Some("gpsp"), "RomM knows its core");
        assert_eq!(on_romm.bytes, a.continue_bytes("gpsp").unwrap());

        assert_eq!(b.start(&romm, "gpsp", None, SAVE), Down::Came);
        assert_eq!(b.continue_bytes("gpsp"), a.continue_bytes("gpsp"), "byte for byte the moment A kept");
        assert_eq!(crate::state_file::read(&b.auto("gpsp")).unwrap(), moment("A"), "and it reads back as the moment");
        if beside {
            assert_eq!(crate::frozen_phone::read_mark(&b.moments("gpsp").base), Some(b.mark("gpsp")), "the start knows gpSP made it");
        }
        // A later start: nothing new on RomM, nothing comes again.
        assert_eq!(b.start(&romm, "gpsp", None, SAVE), Down::Same);
        assert_eq!(romm.downloads.load(Ordering::Relaxed), 1);
    }
}

#[test]
fn another_cores_continue_is_left_alone_and_the_one_here_stays() {
    let romm = Romm::default();
    let (a, c) = (Pocket::new(true), Pocket::new(true));
    a.quit("gpsp", &moment("A"), NOW + 100);
    assert_eq!(a.after_game(&romm, "gpsp", NOW, SAVE, true), Up::Sent);
    // C plays the game on armGBA and has a moment of its own there.
    c.quit("armgba", &moment("C on armGBA"), NOW + 50);
    let before = c.files();
    assert_eq!(c.start(&romm, "armgba", None, SAVE), Down::Skipped(Skip::NoneForCore { others: vec!["gpsp".into()] }));
    assert_eq!(c.files(), before, "nothing of C changed");
    assert_eq!(romm.downloads.load(Ordering::Relaxed), 0, "gpSP's moment never came down");
    // And melonDS's is nothing to DSperate's start either: only the core's own name counts.
    a.quit("melondsds", &moment("A on melonDS"), NOW + 120);
    assert_eq!(a.after_game(&romm, "melondsds", NOW + 110, SAVE, true), Up::Sent);
    assert!(matches!(c.start(&romm, "dsperate", None, SAVE), Down::Skipped(Skip::NoneForCore { .. })));
}

#[test]
fn a_continue_from_another_core_here_is_never_replaced() {
    let romm = Romm::default();
    let (a, b) = (Pocket::new(false), Pocket::new(false));
    a.quit("gpsp", &moment("A"), NOW + 100);
    assert_eq!(a.after_game(&romm, "gpsp", NOW, SAVE, true), Up::Sent);
    // B's Continue in the same files was made by mGBA (gpSP and mGBA share them), and B starts on gpSP now.
    b.quit("gpsp", &moment("B on mGBA"), NOW + 10);
    let before = b.files();
    let mgba = Mark::new(EMULATOR, "mgba", &b.moments("gpsp").rom, None).unwrap();
    assert_eq!(b.start(&romm, "gpsp", Some(&mgba), SAVE), Down::Skipped(Skip::OtherMaker));
    // A moment nobody marked is nobody's for sure either.
    assert_eq!(b.start(&romm, "gpsp", None, SAVE), Down::Skipped(Skip::OtherMaker));
    assert_eq!(b.files(), before);
}

#[test]
fn the_continue_here_becomes_previous_quit_with_its_picture() {
    let romm = Romm::default();
    let (a, b) = (Pocket::new(false), Pocket::new(false));
    b.quit("gpsp", &moment("B, older"), NOW + 10);
    let picture = crate::slots::preview_path(&b.auto("gpsp"));
    std::fs::write(&picture, b"B's picture").unwrap();
    a.quit("gpsp", &moment("A, newer"), NOW + 100);
    assert_eq!(a.after_game(&romm, "gpsp", NOW + 50, SAVE, true), Up::Sent);

    assert_eq!(b.start(&romm, "gpsp", Some(&b.mark("gpsp")), SAVE), Down::Came);
    assert_eq!(crate::state_file::read(&b.auto("gpsp")).unwrap(), moment("A, newer"));
    assert_eq!(b.previous_quit("gpsp"), Some(moment("B, older")), "B's own moment is under Load");
    assert_eq!(std::fs::read(crate::slots::preview_path(&crate::slots::prev_path(&b.auto("gpsp")))).unwrap(), b"B's picture");
    assert!(!picture.exists(), "no picture of B's moment on A's Continue");
}

#[test]
fn newer_play_here_stays() {
    let romm = Romm::default();
    let (a, b) = (Pocket::new(true), Pocket::new(true));
    a.quit("gpsp", &moment("A"), NOW + 100);
    assert_eq!(a.after_game(&romm, "gpsp", NOW, SAVE, true), Up::Sent);
    b.quit("gpsp", &moment("B, played later"), NOW + 500);
    let before = b.files();
    assert_eq!(b.start(&romm, "gpsp", None, SAVE), Down::Skipped(Skip::NotNewer));
    assert_eq!(b.files(), before);
    // B's own after its game goes up and then is RomM's; A takes it at its next start.
    assert_eq!(b.after_game(&romm, "gpsp", NOW + 400, SAVE, true), Up::Sent);
    assert_eq!(a.start(&romm, "gpsp", None, SAVE), Down::Came);
    assert_eq!(crate::state_file::read(&a.auto("gpsp")).unwrap(), moment("B, played later"));
    // A moment this Pocket sent is never taken back over later play here, whatever the clocks say.
    b.quit("gpsp", &moment("B, offline, clock never set"), 1_000);
    assert_eq!(b.start(&romm, "gpsp", None, SAVE), Down::Skipped(Skip::NotNewer));
}

#[test]
fn a_continue_comes_only_with_the_save_it_was_played_with() {
    let romm = Romm::default();
    let (a, b) = (Pocket::new(true), Pocket::new(true));
    a.quit("gpsp", &moment("A"), NOW + 100);
    assert_eq!(a.after_game(&romm, "gpsp", NOW, SAVE, true), Up::Sent);
    assert_eq!(b.start(&romm, "gpsp", None, b"another save"), Down::Skipped(Skip::OtherSave));
    assert!(b.continue_bytes("gpsp").is_none());
    // And a Continue goes up only once its save is on RomM: it waits for it.
    let c = Pocket::new(true);
    c.quit("gpsp", &moment("C"), NOW + 200);
    assert_eq!(c.after_game(&romm, "gpsp", NOW + 150, b"C's save", false), Up::Held);
    assert_eq!(romm.uploads.load(Ordering::Relaxed), 1);
    let yes = || true;
    assert_eq!(send_pending(&c.ctx(&romm, &yes), ROM, &|k| Some(c.moments(k)), &save_word(Some(b"C's save")), true), Up::Sent);
}

#[test]
fn a_broken_download_changes_nothing_and_goes_on_next_time() {
    let romm = Romm::default();
    let (a, b) = (Pocket::new(false), Pocket::new(false));
    a.quit("gpsp", &moment("A"), NOW + 100);
    assert_eq!(a.after_game(&romm, "gpsp", NOW, SAVE, true), Up::Sent);
    b.quit("gpsp", &moment("B"), NOW + 10);
    let before = b.files();
    let mark = b.mark("gpsp");

    romm.cut.store(true, Ordering::Relaxed);
    assert_eq!(b.start(&romm, "gpsp", Some(&mark), SAVE), Down::Waiting(Failure::Broke));
    assert_eq!(b.files(), before, "the Continue here is as it was");
    romm.garbled.store(true, Ordering::Relaxed);
    assert_eq!(b.start(&romm, "gpsp", Some(&mark), SAVE), Down::Waiting(Failure::WrongSize));
    assert_eq!(b.files(), before, "bytes other than RomM's never land");
    romm.offline.store(true, Ordering::Relaxed);
    assert_eq!(b.start(&romm, "gpsp", Some(&mark), SAVE), Down::Waiting(Failure::Unreachable));
    assert_eq!(b.files(), before);

    romm.offline.store(false, Ordering::Relaxed);
    assert_eq!(b.start(&romm, "gpsp", Some(&mark), SAVE), Down::Came);
    assert_eq!(crate::state_file::read(&b.auto("gpsp")).unwrap(), moment("A"));
    assert!(std::fs::read_dir(b.auto("gpsp").parent().unwrap()).unwrap().flatten().all(|e| !e.file_name().to_string_lossy().ends_with(".part")), "nothing half-written left beside it");
}

#[test]
fn a_game_that_starts_meanwhile_keeps_its_continue() {
    let romm = Romm::default();
    let (a, b) = (Pocket::new(true), Pocket::new(true));
    a.quit("gpsp", &moment("A"), NOW + 100);
    assert_eq!(a.after_game(&romm, "gpsp", NOW, SAVE, true), Up::Sent);
    b.quit("gpsp", &moment("B"), NOW + 10);
    let before = b.files();
    *romm.gate_on_fetch.lock().unwrap() = Some(b.gate.clone());
    assert_eq!(b.start(&romm, "gpsp", None, SAVE), Down::Late);
    assert_eq!(b.files(), before, "nothing written while the game runs");
    b.gate.open();
    assert_eq!(b.start(&romm, "gpsp", None, SAVE), Down::Came);
}

#[test]
fn a_continue_in_use_is_never_replaced() {
    let romm = Romm::default();
    let (a, b) = (Pocket::new(true), Pocket::new(true));
    a.quit("gpsp", &moment("A"), NOW + 100);
    assert_eq!(a.after_game(&romm, "gpsp", NOW, SAVE, true), Up::Sent);
    // A start took B's Continue and never quit (a crash, power off).
    b.quit("gpsp", &moment("B"), NOW + 10);
    std::fs::rename(b.auto("gpsp"), crate::slots::taken_auto_path(&b.auto("gpsp"))).unwrap();
    let before = b.files();
    assert_eq!(b.start(&romm, "gpsp", None, SAVE), Down::Skipped(Skip::InUse));
    assert_eq!(b.files(), before);
}

#[test]
fn only_pocket_uis_own_continue_is_taken() {
    let romm = Romm::default();
    let b = Pocket::new(true);
    // RomM's player in the browser saved a state of the game, even one named like ours: no labels, never ours.
    romm.add_foreign("Golden Sun.state", "gpsp", &encoded(&moment("web")));
    romm.add_foreign(&file_name("gpsp"), "gpsp", &encoded(&moment("web")));
    assert!(matches!(b.start(&romm, "gpsp", None, SAVE), Down::Skipped(Skip::NoneForCore { .. })));
    assert!(b.continue_bytes("gpsp").is_none());
}

#[test]
fn labels_that_didnt_go_on_mean_the_continue_goes_again_and_no_pocket_takes_half_of_it() {
    let romm = Romm::default();
    let (a, b) = (Pocket::new(true), Pocket::new(true));
    a.quit("gpsp", &moment("A1"), NOW + 100);
    assert_eq!(a.after_game(&romm, "gpsp", NOW, SAVE, true), Up::Sent);
    // The next moment's bytes go up, its labels don't: RomM has new bytes under the old MD5.
    a.quit("gpsp", &moment("A2"), NOW + 300);
    romm.no_labels.store(true, Ordering::Relaxed);
    assert_eq!(a.after_game(&romm, "gpsp", NOW + 200, SAVE, true), Up::Waiting(Failure::Server(500)));
    assert_eq!(b.start(&romm, "gpsp", None, SAVE), Down::Waiting(Failure::WrongSize), "the MD5 doesn't match: not taken");
    assert!(b.continue_bytes("gpsp").is_none());
    // The next sync sends it again, labels and all.
    romm.no_labels.store(false, Ordering::Relaxed);
    let yes = || true;
    assert_eq!(send_pending(&a.ctx(&romm, &yes), ROM, &|k| Some(a.moments(k)), &save_word(Some(SAVE)), true), Up::Sent);
    assert_eq!(b.start(&romm, "gpsp", None, SAVE), Down::Came);
    assert_eq!(crate::state_file::read(&b.auto("gpsp")).unwrap(), moment("A2"));
}

#[test]
fn offline_the_continue_waits_and_goes_with_the_next_sync() {
    let romm = Romm::default();
    let a = Pocket::new(true);
    a.quit("gpsp", &moment("A"), NOW + 100);
    romm.offline.store(true, Ordering::Relaxed);
    assert_eq!(a.after_game(&romm, "gpsp", NOW, SAVE, true), Up::Waiting(Failure::Unreachable));
    assert_eq!(Book::load(&a.data).pending(), vec![ROM], "it waits");
    romm.offline.store(false, Ordering::Relaxed);
    let yes = || true;
    assert_eq!(send_pending(&a.ctx(&romm, &yes), ROM, &|k| Some(a.moments(k)), &save_word(Some(SAVE)), true), Up::Sent);
    assert!(Book::load(&a.data).pending().is_empty());
    // A session that kept no new Continue sends nothing.
    assert_eq!(a.after_game(&romm, "gpsp", NOW + 1_000, SAVE, true), Up::Nothing);
    assert_eq!(romm.uploads.load(Ordering::Relaxed), 1);
}

#[test]
fn a_huge_continue_stays_on_this_pocket() {
    let romm = Romm::default();
    let (a, b) = (Pocket::new(true), Pocket::new(true));
    a.quit("ppsspp", &moment("A"), NOW + 100);
    let auto = a.auto("ppsspp");
    std::fs::File::options().write(true).open(&auto).unwrap().set_len(MAX_STATE + 1).unwrap();
    set_time(&auto, NOW + 100);
    assert!(matches!(a.after_game(&romm, "ppsspp", NOW, SAVE, true), Up::Dropped(_)));
    assert_eq!(romm.uploads.load(Ordering::Relaxed), 0, "nothing went up");
    // One RomM says is huge never starts to come down.
    a.quit("ppsspp", &moment("A small"), NOW + 200);
    assert_eq!(a.after_game(&romm, "ppsspp", NOW + 150, SAVE, true), Up::Sent);
    romm.rows.lock().unwrap()[0].said_size = Some(MAX_STATE + 1);
    assert_eq!(b.start(&romm, "ppsspp", None, SAVE), Down::Skipped(Skip::TooBig));
    assert_eq!(romm.downloads.load(Ordering::Relaxed), 0);
}

#[test]
fn a_sync_no_longer_wanted_does_nothing() {
    let romm = Romm::default();
    let (a, b) = (Pocket::new(true), Pocket::new(true));
    a.quit("gpsp", &moment("A"), NOW + 100);
    note_session(&a.data, ROM, "gpsp", &a.moments("gpsp"), NOW);
    let no = || false;
    assert_eq!(send_pending(&a.ctx(&romm, &no), ROM, &|k| Some(a.moments(k)), &save_word(Some(SAVE)), true), Up::Nothing);
    assert_eq!(romm.uploads.load(Ordering::Relaxed), 0);
    let yes = || true;
    assert_eq!(send_pending(&a.ctx(&romm, &yes), ROM, &|k| Some(a.moments(k)), &save_word(Some(SAVE)), true), Up::Sent);
    assert_eq!(before_start(&b.ctx(&romm, &no), ROM, "gpsp", &b.moments("gpsp"), None, &save_word(Some(SAVE)), &AtomicBool::new(false)), Down::Same);
    assert!(b.continue_bytes("gpsp").is_none());
}

#[test]
fn an_older_romm_without_states_is_asked_once_and_the_save_sync_goes_on() {
    for (states, labels) in [(404, 0), (405, 0), (0, 404), (0, 405)] {
        let romm = Romm::default();
        romm.no_states.store(states, Ordering::Relaxed);
        romm.no_state_labels.store(labels, Ordering::Relaxed);
        let a = Pocket::new(true);
        a.quit("gpsp", &moment("A"), NOW + 100);
        assert!(matches!(a.after_game(&romm, "gpsp", NOW, SAVE, true), Up::Dropped(_)), "{states}/{labels}");
        assert!(Book::load(&a.data).pending().is_empty(), "nothing waits for a RomM that can't take it");
        // The next game's end and the retries after it send nothing again.
        let yes = || true;
        assert_eq!(send_pending(&a.ctx(&romm, &yes), ROM, &|k| Some(a.moments(k)), &save_word(Some(SAVE)), true), Up::Nothing);
        assert_eq!(a.after_game(&romm, "gpsp", NOW + 1_000, SAVE, true), Up::Nothing, "a session that kept no new Continue");
        // Nor a new Continue after the next game: that RomM isn't asked again for a while.
        a.quit("gpsp", &moment("A, next game"), NOW + 2_100);
        assert_eq!(a.after_game(&romm, "gpsp", NOW + 2_000, SAVE, true), Up::Nothing);
        assert!(Book::load(&a.data).pending().is_empty());
        assert_eq!(romm.uploads.load(Ordering::Relaxed), 1, "asked once: {states}/{labels}");
        assert!(a.continue_bytes("gpsp").is_some(), "the Continue here stays as it is");
    }
}
