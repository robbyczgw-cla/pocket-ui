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
    /// Runs once at the next request of its kind ("list", "fetch", "upload"), before RomM answers it: what happens on the
    /// Pocket meanwhile (the switch goes off).
    meanwhile: Mutex<Option<(&'static str, Box<dyn FnOnce() + Send>)>>,
    labels_put: AtomicU64,
    /// The next download's row is deleted on RomM just before it is asked for (404).
    gone_on_fetch: AtomicBool,
    /// Optional `core` field override per row ID for `/api/states`.
    row_cores: Mutex<std::collections::HashMap<u64, String>>,
    /// Optional `GET /api/roms/{id}` response for RomM 5.5.2 snapshot state bank tests.
    rom_detail: Mutex<Option<serde_json::Value>>,
    /// `GET /api/roms/{id}` answers this status instead (0: no answer at all, a timeout), while `/api/states` answers.
    rom_detail_fails: AtomicU64,
    /// Raw state bytes keyed by snapshot state ID (`GET /api/states/{id}/content`).
    snapshot_state_blobs: Mutex<std::collections::HashMap<u64, Vec<u8>>>,
    /// Last upload URL received by `POST /api/states`.
    last_upload_url: Mutex<Option<String>>,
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
    fn at(&self, kind: &str) {
        let mut m = self.meanwhile.lock().unwrap();
        if m.as_ref().is_some_and(|(k, _)| *k == kind) {
            let (_, f) = m.take().unwrap();
            drop(m);
            f();
        }
    }

    fn json_with_core(r: &Row, core: Option<&str>) -> serde_json::Value {
        serde_json::json!({
            "id": r.id, "rom_id": r.rom, "user_id": 1, "file_name": r.file_name, "file_size_bytes": r.said_size.unwrap_or(r.bytes.len() as u64),
            "updated_at": iso(r.updated), "created_at": iso(r.updated), "emulator": r.emulator, "core": core,
            "missing_from_fs": false, "labels": r.labels, "screenshot": null,
        })
    }

    fn json(r: &Row) -> serde_json::Value {
        Self::json_with_core(r, None)
    }

    /// Another program's state of the game (RomM's player in the browser): no pocket-ui labels.
    fn add_foreign(&self, file_name: &str, emulator: &str, bytes: &[u8]) {
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let updated = NOW + 5_000;
        self.rows.lock().unwrap().push(Row { id, rom: ROM, file_name: file_name.into(), emulator: Some(emulator.into()), bytes: bytes.to_vec(), updated, labels: Vec::new(), said_size: None });
    }

    /// A Continue a Pocket on 0.10 or 0.11 put on RomM: the card's compressed file under the old name, its MD5 that file's.
    fn add_packed(&self, core: &str, raw: &[u8], played: u64, save: &[u8]) -> Vec<u8> {
        let bytes = encoded(raw);
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let updated = NOW + self.clock.fetch_add(10, Ordering::Relaxed);
        let labels = vec![format!("{PLAYED}{}", romm_saves::iso_utc(played)), format!("{STATE_MD5}{}", crate::md5::hex(&bytes)), format!("{SAVE_MD5}{}", save_word(Some(save)))];
        self.rows.lock().unwrap().push(Row { id, rom: ROM, file_name: packed_file_name(core), emulator: Some(core.into()), bytes: bytes.clone(), updated, labels, said_size: None });
        bytes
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
                self.at("list");
                let rom: u64 = query(url, "rom_id").unwrap().parse().unwrap();
                let cores = self.row_cores.lock().unwrap();
                ok(serde_json::Value::Array(
                    self.rows
                        .lock()
                        .unwrap()
                        .iter()
                        .filter(|r| r.rom == rom)
                        .map(|r| Self::json_with_core(r, cores.get(&r.id).map(String::as_str)))
                        .collect(),
                ))
            }
            ("GET", p) if p == format!("/api/roms/{ROM}") => {
                if let Some(code) = self.rom_detail_fails.load(Ordering::Relaxed).checked_sub(1) {
                    return Answer { status: code as u16, body: Vec::new() };
                }
                if let Some(detail) = self.rom_detail.lock().unwrap().clone() {
                    ok(detail)
                } else {
                    Answer { status: 404, body: Vec::new() }
                }
            }
            ("PUT", p) if p.starts_with("/api/states/") && p.ends_with("/labels") => {
                if self.no_labels.load(Ordering::Relaxed) {
                    return Answer { status: 500, body: Vec::new() };
                }
                if let n @ 1.. = self.no_state_labels.load(Ordering::Relaxed) {
                    return Answer { status: n as u16, body: br#"{"detail":"Not Found"}"#.to_vec() };
                }
                self.labels_put.fetch_add(1, Ordering::Relaxed);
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
        self.at("fetch");
        if let Some(g) = self.gate_on_fetch.lock().unwrap().take() {
            g.close();
        }
        let path = url.trim_start_matches("http://romm");
        let id: u64 = path.trim_start_matches("/api/states/").trim_end_matches("/content").parse().unwrap();
        if self.gone_on_fetch.swap(false, Ordering::Relaxed) {
            self.rows.lock().unwrap().retain(|r| r.id != id);
        }
        let mut bytes = match self.rows.lock().unwrap().iter().find(|r| r.id == id).cloned() {
            Some(r) => r.bytes,
            None => match self.snapshot_state_blobs.lock().unwrap().get(&id).cloned() {
                Some(b) => b,
                None => return Fetched::Status(404),
            },
        };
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
        *self.last_upload_url.lock().unwrap() = Some(url.to_string());
        self.uploads.fetch_add(1, Ordering::Relaxed);
        self.at("upload");
        if let n @ 1.. = self.no_states.load(Ordering::Relaxed) {
            return Answer { status: n as u16, body: br#"{"detail":"Not Found"}"#.to_vec() };
        }
        let rom: u64 = query(url, "rom_id").unwrap().parse().unwrap();
        let emulator = query(url, "emulator").map(str::to_string);
        // RomM 5.5.2 keeps the `core` an upload names; one that names none leaves the row's as it was.
        let core = query(url, "core").map(str::to_string);
        let bytes = std::fs::read(file).unwrap();
        let updated = NOW + self.clock.fetch_add(10, Ordering::Relaxed);
        let mut rows = self.rows.lock().unwrap();
        // RomM 5.4: a state of the same name and game is updated in place (its labels stay until they are put anew).
        if let Some(r) = rows.iter_mut().find(|r| r.rom == rom && r.file_name == name) {
            r.bytes = bytes;
            r.emulator = emulator;
            r.updated = updated;
            let (id, body) = (r.id, Self::json(r).to_string().into_bytes());
            drop(rows);
            if let Some(c) = core {
                self.row_cores.lock().unwrap().insert(id, c);
            }
            return Answer { status: 200, body };
        }
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let r = Row { id, rom, file_name: name.into(), emulator, bytes, updated, labels: Vec::new(), said_size: None };
        let body = Self::json(&r).to_string().into_bytes();
        rows.push(r);
        drop(rows);
        if let Some(c) = core {
            self.row_cores.lock().unwrap().insert(id, c);
        }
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
        crate::state_file::lay_out(&auto, raw).unwrap();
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

    /// [`Pocket::files`] without the private ones, which hold no moment: the parked mark, and files that were emptied.
    fn named(&self) -> Vec<(PathBuf, Vec<u8>)> {
        let (private, named): (Vec<_>, Vec<_>) = self.files().into_iter().partition(|(p, _)| crate::moments::outside::stays_here(p.file_name().unwrap()));
        assert!(private.iter().all(|(p, b)| b.len() < 32 && !p.ends_with(".held")), "{:?}", private.iter().map(|(p, b)| (p, b.len())).collect::<Vec<_>>());
        named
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
    crate::state_file::lay_out(&p, raw).unwrap();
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
        assert_eq!(on_romm.emulator.as_deref(), Some(ROMM_RUNNER), "named for pocket-core, never for a browser core");
        assert_eq!(core_of(&on_romm.file_name), Some("gpsp"), "its core is in its name");
        assert_eq!(on_romm.bytes, moment("A"), "the moment as the core wrote it");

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
    // A 0.11 Pocket's Continue of another core counts as that core's too.
    romm.add_packed("mgba", &moment("on mGBA"), NOW + 90, SAVE);
    assert_eq!(c.start(&romm, "armgba", None, SAVE), Down::Skipped(Skip::NoneForCore { others: vec!["gpsp".into(), "mgba".into()] }));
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
    romm.add_foreign(&file_name("gpsp"), "gpsp", &moment("web"));
    romm.add_foreign(&packed_file_name("gpsp"), "gpsp", &encoded(&moment("web")));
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

/// A player's report: RomM's player in the browser and RetroArch couldn't load a Continue pocket-ui put there, not even
/// with the same core, because it went up as the card's compressed file (`state_file`'s `PCKSTZ` header). It goes up as
/// the moment the core wrote, a plain `.state`, labelled with that moment's MD5; on the other Pocket it lands as a
/// Continue file again (compressed, its checksums) that reads back byte for byte, and counts as RomM's from then on.
#[test]
fn a_continue_goes_up_as_a_plain_state_and_lands_as_a_continue_file() {
    let romm = Romm::default();
    let (a, b) = (Pocket::new(true), Pocket::new(false));
    let raw = moment("A, plain");
    a.quit("gambatte", &raw, NOW + 100);
    assert!(a.continue_bytes("gambatte").unwrap().starts_with(b"PCKSTZ"), "the card keeps it compressed");
    assert_eq!(a.after_game(&romm, "gambatte", NOW, SAVE, true), Up::Sent);
    let up = romm.row("gambatte").expect("on RomM");
    assert_eq!(up.file_name, "pocket-ui-continue-gambatte.state", "a state file by name");
    assert_eq!(up.emulator.as_deref(), Some(ROMM_RUNNER), "pocket-core's, not the browser's Gambatte");
    assert!(!up.bytes.starts_with(b"PCKSTZ"), "no pocket-ui header in what went up");
    assert_eq!(up.bytes, raw, "the moment byte for byte as the core wrote it");
    assert!(up.labels.contains(&format!("{STATE_MD5}{}", crate::md5::hex(&raw))), "its MD5 is the moment's: {:?}", up.labels);
    assert!(up.labels.contains(&format!("{SAVE_MD5}{}", save_word(Some(SAVE)))));
    assert!(up.labels.iter().any(|l| l.starts_with(PLAYED)));
    assert!(!std::fs::read_dir(crate::romm::dir(&a.data).join(WORK_DIR)).unwrap().flatten().any(|_| true), "no work file left");

    assert_eq!(b.start(&romm, "gambatte", Some(&b.mark("gambatte")), SAVE), Down::Came);
    let landed = b.continue_bytes("gambatte").unwrap();
    assert!(landed.starts_with(b"PCKSTZ\x01\0"), "a Continue file as pocket-core writes it");
    assert!(whole(&landed).is_some(), "its own checksums hold");
    assert_eq!(crate::state_file::read(&b.auto("gambatte")).unwrap(), raw, "and it reads back byte for byte");
    // Both Pockets know it as RomM's now: nothing comes again, nothing goes again.
    assert_eq!(b.start(&romm, "gambatte", Some(&b.mark("gambatte")), SAVE), Down::Same);
    assert_eq!(a.start(&romm, "gambatte", None, SAVE), Down::Same);
    assert_eq!(romm.downloads.load(Ordering::Relaxed), 1);
    // A plain state whose bytes aren't the ones labelled never lands.
    a.quit("gambatte", &moment("A, later"), NOW + 300);
    assert_eq!(a.after_game(&romm, "gambatte", NOW + 200, SAVE, true), Up::Sent);
    let before = b.files();
    romm.garbled.store(true, Ordering::Relaxed);
    assert_eq!(b.start(&romm, "gambatte", Some(&b.mark("gambatte")), SAVE), Down::Waiting(Failure::WrongSize));
    assert_eq!(b.files(), before);
    assert_eq!(b.start(&romm, "gambatte", Some(&b.mark("gambatte")), SAVE), Down::Came);
    assert_eq!(crate::state_file::read(&b.auto("gambatte")).unwrap(), moment("A, later"));
}

/// A Pocket still on 0.10 or 0.11 put its Continue on RomM as the card's compressed file (`.pstate.auto.z`, its MD5 that
/// file's): it still comes down as it is, checked by size, MD5 and its own checksums, and lands under the same guards. A
/// Pocket that sent it itself before the update knows it as its own and takes nothing; a newer plain one wins over it.
#[test]
fn a_continue_from_a_0_11_pocket_still_comes_down() {
    let romm = Romm::default();
    let b = Pocket::new(true);
    let old = romm.add_packed("gpsp", &moment("from 0.11"), NOW + 100, SAVE);
    assert_eq!(b.start(&romm, "gpsp", None, b"another save"), Down::Skipped(Skip::OtherSave), "still only with its save");
    assert_eq!(b.start(&romm, "gpsp", None, SAVE), Down::Came);
    assert_eq!(b.continue_bytes("gpsp").unwrap(), old, "as it was on the old Pocket's card");
    assert_eq!(crate::state_file::read(&b.auto("gpsp")).unwrap(), moment("from 0.11"));
    assert_eq!(crate::frozen_phone::read_mark(&b.moments("gpsp").base), Some(b.mark("gpsp")));
    assert_eq!(b.start(&romm, "gpsp", None, SAVE), Down::Same);

    // A damaged old one (its bytes and its MD5 label agree, its own checksum doesn't) never lands.
    let c = Pocket::new(true);
    let mut bad = encoded(&moment("damaged"));
    let n = bad.len() - 1;
    bad[n] ^= 0x55;
    let id = romm.next.fetch_add(1, Ordering::Relaxed) + 1;
    let labels = vec![format!("{PLAYED}{}", romm_saves::iso_utc(NOW + 500)), format!("{STATE_MD5}{}", crate::md5::hex(&bad)), format!("{SAVE_MD5}{}", save_word(Some(SAVE)))];
    romm.rows.lock().unwrap().push(Row { id, rom: ROM, file_name: packed_file_name("mgba"), emulator: Some("mgba".into()), bytes: bad, updated: NOW + 9_000, labels, said_size: None });
    assert_eq!(c.start(&romm, "mgba", None, SAVE), Down::Waiting(Failure::WrongSize));
    assert!(c.continue_bytes("mgba").is_none());

    // The Pocket that sent it on 0.11 (its book agreed on the file's MD5) is updated: its Continue is RomM's, nothing comes.
    let a = Pocket::new(true);
    a.quit("gpsp", &moment("from 0.11"), NOW + 100);
    update_book(&a.data, |bk| {
        bk.games.entry(ROM).or_default().agreed.insert("gpsp".into(), crate::md5::hex(&old));
    });
    assert_eq!(a.start(&romm, "gpsp", None, SAVE), Down::Same);
    assert_eq!(romm.downloads.load(Ordering::Relaxed), 2, "only B's and C's");
    // It plays on and sends a plain one; the old row stays for 0.11 Pockets, the newer plain one is what B takes.
    a.quit("gpsp", &moment("A on 0.12"), NOW + 400);
    assert_eq!(a.after_game(&romm, "gpsp", NOW + 300, SAVE, true), Up::Sent);
    assert!(romm.rows.lock().unwrap().iter().any(|r| r.file_name == packed_file_name("gpsp")), "the old row is left as it is");
    assert_eq!(b.start(&romm, "gpsp", None, SAVE), Down::Came);
    assert_eq!(crate::state_file::read(&b.auto("gpsp")).unwrap(), moment("A on 0.12"));
    assert_eq!(b.previous_quit("gpsp"), Some(moment("from 0.11")), "the 0.11 one is Previous quit");
}

/// Settings → Games → RomM → Sync Continue states Off (settings.json): a Continue neither goes up nor comes down, nothing
/// waits for it, and RomM isn't asked; On again, the next game's Continue goes as before. (The in-game save syncing on
/// meanwhile: `romm_saves_tests`.)
#[test]
fn sync_continue_states_off_sends_and_takes_nothing() {
    let romm = Romm::default();
    let (a, b) = (Pocket::new(true), Pocket::new(true));
    let switch = |p: &Pocket, off: bool| {
        std::fs::create_dir_all(&p.data).unwrap();
        crate::settings::Settings { onboarded: true, romm_states_off: off, ..Default::default() }.save(&p.data);
    };
    a.quit("gpsp", &moment("A"), NOW + 100);
    assert_eq!(a.after_game(&romm, "gpsp", NOW, SAVE, true), Up::Sent);
    switch(&a, true);
    switch(&b, true);
    a.quit("gpsp", &moment("A, off"), NOW + 300);
    assert_eq!(a.after_game(&romm, "gpsp", NOW + 200, SAVE, true), Up::Nothing);
    assert!(Book::load(&a.data).pending().is_empty(), "nothing waits");
    assert_eq!(b.start(&romm, "gpsp", None, SAVE), Down::Skipped(Skip::Off));
    assert!(b.continue_bytes("gpsp").is_none());
    assert_eq!((romm.uploads.load(Ordering::Relaxed), romm.downloads.load(Ordering::Relaxed)), (1, 0));
    switch(&a, false);
    switch(&b, false);
    a.quit("gpsp", &moment("A, on again"), NOW + 500);
    assert_eq!(a.after_game(&romm, "gpsp", NOW + 400, SAVE, true), Up::Sent);
    assert_eq!(b.start(&romm, "gpsp", None, SAVE), Down::Came);
    assert_eq!(crate::state_file::read(&b.auto("gpsp")).unwrap(), moment("A, on again"));
}

/// Settings → Games → RomM → Sync Continue states saved as `off` in `data`, as the page saves it; Off also tells a sync
/// under way (`switched_off`), as the page does.
fn switch_states(data: &Path, off: bool) {
    std::fs::create_dir_all(data).unwrap();
    crate::settings::Settings { onboarded: true, romm_states_off: off, ..Default::default() }.save(data);
    if off {
        switched_off(data);
    }
}

/// A Continue a 0.10 or 0.11 Pocket sent comes down only unpacked whole: a file whose own moment checksum fails (its
/// compressed bytes' checksum right) never lands, and neither does one that says it holds a moment bigger than a Continue
/// that syncs (a small file that would unpack to a huge one), however right its checksums.
#[test]
fn a_0_11_continue_is_unpacked_whole_before_it_lands_and_never_unpacks_too_big() {
    let romm = Romm::default();
    let push = |core: &str, bytes: Vec<u8>| {
        let id = romm.next.fetch_add(1, Ordering::Relaxed) + 1;
        let labels = vec![format!("{PLAYED}{}", romm_saves::iso_utc(NOW + 500)), format!("{STATE_MD5}{}", crate::md5::hex(&bytes)), format!("{SAVE_MD5}{}", save_word(Some(SAVE)))];
        romm.rows.lock().unwrap().push(Row { id, rom: ROM, file_name: packed_file_name(core), emulator: Some(core.into()), bytes, updated: NOW + 9_000, labels, said_size: None });
    };
    // The moment's own checksum (bytes 24..28) is wrong; the header, the length and the compressed bytes' checksum agree.
    let mut wrong = encoded(&moment("inner damage"));
    wrong[24] ^= 0x01;
    assert!(whole(&wrong).is_some() && crate::state_file::unpack_packed(&wrong).is_err());
    push("gpsp", wrong);
    // 49 MiB of one byte packs to a small file whose checksums all agree.
    let bomb = crate::state_file::pack(&vec![0u8; (MAX_STATE + (1 << 20)) as usize]).unwrap();
    assert!((bomb.len() as u64) < MAX_STATE / 64);
    push("mgba", bomb);
    let b = Pocket::new(true);
    assert_eq!(b.start(&romm, "gpsp", None, SAVE), Down::Waiting(Failure::WrongSize));
    assert!(b.continue_bytes("gpsp").is_none());
    let c = Pocket::new(true);
    c.quit("mgba", &moment("C's own"), NOW + 50);
    let before = c.files();
    assert_eq!(c.start(&romm, "mgba", None, SAVE), Down::Waiting(Failure::WrongSize));
    assert_eq!(c.files(), before, "nothing landed, nothing moved");
}

/// Sync Continue states switched Off while a sync runs: it stops before its next request. An upload under way puts no
/// labels on (no Pocket takes the file), nothing waits after; a start's sync asks for no Continue after the list, and one
/// that came down meanwhile isn't put in place. A moment kept before Off never goes up, even when the switch is On again
/// before its sync's turn.
#[test]
fn switching_continue_states_off_stops_a_sync_under_way() {
    let romm = Romm::default();
    let a = Pocket::new(true);
    // Off while the bytes go up.
    a.quit("gpsp", &moment("A"), NOW + 100);
    let data = a.data.clone();
    *romm.meanwhile.lock().unwrap() = Some(("upload", Box::new(move || switch_states(&data, true))));
    assert_eq!(a.after_game(&romm, "gpsp", NOW, SAVE, true), Up::Nothing);
    assert_eq!((romm.uploads.load(Ordering::Relaxed), romm.labels_put.load(Ordering::Relaxed)), (1, 0), "no labels after Off");
    assert!(Book::load(&a.data).pending().is_empty(), "nothing waits");

    // Off and On again before the waiting moment's turn: it stays here.
    switch_states(&a.data, false);
    let started = now_secs().saturating_sub(5);
    a.quit("gpsp", &moment("A, kept before Off"), started + 1);
    assert!(note_session(&a.data, ROM, "gpsp", &a.moments("gpsp"), started));
    let at = switch_states_at(&a.data);
    switch_states(&a.data, false);
    let yes = || true;
    assert_eq!(send_pending(&a.ctx(&romm, &yes), ROM, &|c| Some(a.moments(c)), &save_word(Some(SAVE)), true), Up::Nothing);
    assert_eq!(romm.uploads.load(Ordering::Relaxed), 1, "it never went up");
    assert!(Book::load(&a.data).pending().is_empty());
    // The page's worker clears the book of what was kept before Off (a restart in between sends nothing either).
    assert!(note_session(&a.data, ROM, "gpsp", &a.moments("gpsp"), started));
    forget_pending(&a.data, at);
    assert!(Book::load(&a.data).pending().is_empty());

    // RomM has a newer Continue; Off right after its list was read: nothing more is asked for.
    let c = Pocket::new(true);
    c.quit("gpsp", &moment("C"), NOW + 900);
    assert_eq!(c.after_game(&romm, "gpsp", NOW + 800, SAVE, true), Up::Sent);
    let b = Pocket::new(true);
    let data = b.data.clone();
    *romm.meanwhile.lock().unwrap() = Some(("list", Box::new(move || switch_states(&data, true))));
    assert_eq!(b.start(&romm, "gpsp", None, SAVE), Down::Skipped(Skip::Off));
    assert_eq!(romm.downloads.load(Ordering::Relaxed), 0);
    // Off while it comes down: it isn't put in place.
    switch_states(&b.data, false);
    let data = b.data.clone();
    *romm.meanwhile.lock().unwrap() = Some(("fetch", Box::new(move || switch_states(&data, true))));
    assert_eq!(b.start(&romm, "gpsp", None, SAVE), Down::Skipped(Skip::Off));
    assert_eq!(romm.downloads.load(Ordering::Relaxed), 1);
    assert!(b.continue_bytes("gpsp").is_none());
    switch_states(&b.data, false);
    assert_eq!(b.start(&romm, "gpsp", None, SAVE), Down::Came, "On again: it comes");
}

/// Off as the page switches it (`switch_states`), the time it went off.
fn switch_states_at(data: &Path) -> u64 {
    std::fs::create_dir_all(data).unwrap();
    crate::settings::Settings { onboarded: true, romm_states_off: true, ..Default::default() }.save(data);
    switched_off(data)
}

/// A mixed fleet: a Pocket on 0.11 that comes back online sends its older Continue (`.pstate.auto.z`) after a newer plain
/// one went up from a Pocket on 0.12. Play decides, not when RomM got it: the next Pocket lands in the newer play. And
/// when the latest doesn't fit (another in-game save, or damaged on the way), the one under the other name still comes.
#[test]
fn a_late_0_11_upload_never_buries_newer_play_and_a_misfit_hides_nothing() {
    let romm = Romm::default();
    let a = Pocket::new(true);
    a.quit("gpsp", &moment("A on 0.12, later play"), NOW + 400);
    assert_eq!(a.after_game(&romm, "gpsp", NOW + 300, SAVE, true), Up::Sent);
    romm.add_packed("gpsp", &moment("0.11, offline, earlier play"), NOW + 100, SAVE);
    let b = Pocket::new(true);
    assert_eq!(b.start(&romm, "gpsp", None, SAVE), Down::Came);
    assert_eq!(crate::state_file::read(&b.auto("gpsp")).unwrap(), moment("A on 0.12, later play"));
    assert_eq!(romm.downloads.load(Ordering::Relaxed), 1);

    // The latest play goes with another in-game save: the older one with this save comes.
    let romm = Romm::default();
    let old = romm.add_packed("mgba", &moment("0.11, this save"), NOW + 100, SAVE);
    let d = Pocket::new(true);
    d.quit("mgba", &moment("D, another save"), NOW + 400);
    assert_eq!(d.after_game(&romm, "mgba", NOW + 300, b"another save", true), Up::Sent);
    let c = Pocket::new(true);
    assert_eq!(c.start(&romm, "mgba", None, SAVE), Down::Came);
    assert_eq!(c.continue_bytes("mgba").unwrap(), old);

    // The latest is damaged on the way: the other one comes (the damaged one is asked for again next time).
    let romm = Romm::default();
    let old = romm.add_packed("mgba", &moment("0.11, fine"), NOW + 100, SAVE);
    d.quit("mgba", &moment("D, garbled on the way"), NOW + 600);
    assert_eq!(d.after_game(&romm, "mgba", NOW + 500, SAVE, true), Up::Sent);
    romm.garbled.store(true, Ordering::Relaxed);
    let e = Pocket::new(true);
    assert_eq!(e.start(&romm, "mgba", None, SAVE), Down::Came);
    assert_eq!(e.continue_bytes("mgba").unwrap(), old);
    assert_eq!(e.start(&romm, "mgba", None, SAVE), Down::Came, "next time the latest comes");
    assert_eq!(crate::state_file::read(&e.auto("mgba")).unwrap(), moment("D, garbled on the way"));
}

/// RomM's newer Continue can't take the one here's name (the card refuses that one step): the Continue here, Previous
/// quit, their pictures and the mark are as they were, and nothing is left beside them.
#[test]
fn a_swap_that_fails_keeps_the_continue_and_previous_quit() {
    use crate::fsutil::owned::steps;
    let romm = Romm::default();
    let c = Pocket::new(true);
    c.quit("gpsp", &moment("C, newer"), NOW + 900);
    assert_eq!(c.after_game(&romm, "gpsp", NOW + 800, SAVE, true), Up::Sent);
    let p = Pocket::new(true);
    let auto = p.moments("gpsp").auto();
    p.quit("gpsp", &moment("older"), NOW);
    std::fs::rename(&auto, crate::slots::prev_path(&auto)).unwrap();
    std::fs::write(crate::slots::preview_path(&crate::slots::prev_path(&auto)), b"older picture").unwrap();
    p.quit("gpsp", &moment("here"), NOW + 100);
    std::fs::write(crate::slots::preview_path(&auto), b"picture here").unwrap();
    let before = p.files();
    let (name, mut tries) = (auto.clone(), 0);
    let refuse = move |step: &'static str, path: &std::path::Path| {
        if step != "rename" || path != name {
            return None;
        }
        tries += 1;
        (tries == 1).then_some(libc::EIO)
    };
    let (got, steps) = steps::record(refuse, || p.start(&romm, "gpsp", None, SAVE));
    assert!(matches!(got, Down::Failed(_)), "{got:?}");
    assert!(steps.iter().any(|e| e.step == "rename" && e.path == auto && e.errno == libc::EIO), "it got as far as that");
    assert_eq!(p.named(), before);
    assert_eq!(crate::state_file::read(&auto).unwrap(), moment("here"));
    assert_eq!(p.previous_quit("gpsp"), Some(moment("older")));
}

/// Off and On again while a sync runs: the sync that began before the Off still ends there. An upload under way puts no
/// labels on, even for a moment kept after the Off's time, and a Continue that came down meanwhile isn't put in place.
#[test]
fn off_and_on_again_ends_a_sync_that_began_before() {
    let romm = Romm::default();
    let a = Pocket::new(true);
    // Its time is later than the Off's: only the Off since the sync began tells it to stop.
    let later = now_secs() + 100;
    a.quit("gpsp", &moment("A"), later);
    let data = a.data.clone();
    *romm.meanwhile.lock().unwrap() = Some(("upload", Box::new(move || {
        switch_states(&data, true);
        switch_states(&data, false);
    })));
    assert_eq!(a.after_game(&romm, "gpsp", NOW, SAVE, true), Up::Nothing);
    assert_eq!((romm.uploads.load(Ordering::Relaxed), romm.labels_put.load(Ordering::Relaxed)), (1, 0), "no labels after Off and On");

    let c = Pocket::new(true);
    c.quit("gpsp", &moment("C"), NOW + 900);
    assert_eq!(c.after_game(&romm, "gpsp", NOW + 800, SAVE, true), Up::Sent);
    let b = Pocket::new(true);
    let data = b.data.clone();
    *romm.meanwhile.lock().unwrap() = Some(("fetch", Box::new(move || {
        switch_states(&data, true);
        switch_states(&data, false);
    })));
    assert_eq!(b.start(&romm, "gpsp", None, SAVE), Down::Skipped(Skip::Off));
    assert_eq!(romm.downloads.load(Ordering::Relaxed), 1);
    assert!(b.continue_bytes("gpsp").is_none(), "the old sync put nothing in place");
    assert_eq!(b.start(&romm, "gpsp", None, SAVE), Down::Came, "the next sync goes as usual");
}

/// RomM's Continue `raw` (a plain one) with a played label as given, RomM's time `updated`.
fn push_plain(romm: &Romm, core: &str, raw: &[u8], played: &str, updated: u64) {
    let id = romm.next.fetch_add(1, Ordering::Relaxed) + 1;
    let labels = vec![format!("{PLAYED}{played}"), format!("{STATE_MD5}{}", crate::md5::hex(raw)), format!("{SAVE_MD5}{}", save_word(Some(SAVE)))];
    romm.rows.lock().unwrap().push(Row { id, rom: ROM, file_name: file_name(core), emulator: Some(core.into()), bytes: raw.to_vec(), updated, labels, said_size: None });
}

/// A Continue that says when it was played goes before one that doesn't say it right, however late RomM got that one; and
/// one gone from RomM between the list and its download (404) passes the turn to the next.
#[test]
fn played_decides_before_romms_time_and_a_gone_one_passes_the_turn() {
    let romm = Romm::default();
    let played = romm.add_packed("gpsp", &moment("played, said so"), NOW + 400, SAVE);
    push_plain(&romm, "gpsp", &moment("no play time"), "not a time", NOW + 9_000);
    let b = Pocket::new(true);
    assert_eq!(b.start(&romm, "gpsp", None, SAVE), Down::Came);
    assert_eq!(b.continue_bytes("gpsp").unwrap(), played);

    let romm = Romm::default();
    let older = romm.add_packed("gpsp", &moment("older play"), NOW + 400, SAVE);
    push_plain(&romm, "gpsp", &moment("latest, deleted meanwhile"), &romm_saves::iso_utc(NOW + 600), NOW + 600);
    romm.gone_on_fetch.store(true, Ordering::Relaxed);
    let c = Pocket::new(true);
    assert_eq!(c.start(&romm, "gpsp", None, SAVE), Down::Came);
    assert_eq!(c.continue_bytes("gpsp").unwrap(), older);
    assert_eq!(romm.downloads.load(Ordering::Relaxed), 2);
}

/// RomM's newer Continue comes, but something that is no moment lies where Previous quit goes: the one here stays the
/// Continue, untouched, and nothing is left beside it.
#[test]
fn a_continue_here_that_cant_be_kept_aside_is_never_replaced() {
    let romm = Romm::default();
    let c = Pocket::new(true);
    c.quit("gpsp", &moment("C, newer"), NOW + 900);
    assert_eq!(c.after_game(&romm, "gpsp", NOW + 800, SAVE, true), Up::Sent);
    let b = Pocket::new(true);
    b.quit("gpsp", &moment("B, older but its own"), NOW + 50);
    let auto = b.auto("gpsp");
    let before = b.files();
    // The card takes no new name for it.
    let name = auto.clone();
    let refuse = move |step: &'static str, path: &Path| (step == "rename" && path != name && !crate::moments::outside::stays_here(path.file_name().unwrap())).then_some(libc::EIO);
    let (got, steps) = crate::fsutil::owned::steps::record(refuse, || b.start(&romm, "gpsp", None, SAVE));
    assert!(matches!(got, Down::Failed(_)), "{got:?}");
    assert!(steps.iter().any(|e| e.step == "rename" && e.errno == libc::EIO), "it got as far as that");
    assert_eq!(b.named(), before, "nothing landed, nothing moved");
    // A folder has Previous quit's name: it stays there, and the Continue here gets a kept name.
    let in_the_way = crate::slots::prev_path(&auto).join("in the way");
    std::fs::create_dir_all(&in_the_way).unwrap();
    assert_eq!(b.start(&romm, "gpsp", None, SAVE), Down::Came);
    assert!(in_the_way.is_dir());
    let kept = crate::frozen_phone::kept(&b.moments("gpsp").base);
    assert_eq!(kept.iter().map(|p| crate::state_file::read(p).unwrap()).collect::<Vec<_>>(), [moment("B, older but its own")]);
}

/// RomM 5.5.2 keeps other programs' states inside `user_channels[default].current.states[core][slot]` (e.g. `"auto"` or
/// `"0"`), without pocket-ui's Continue labels: states of other builds of a core (RomM's player in the browser,
/// RetroArch elsewhere), which pocket-core's core refuses. None is ever taken, under any slot, with or without a battery
/// save in the snapshot; each is counted as a state Continue can't load, and another core's names that core.
#[test]
fn romm_552_snapshot_state_bank_is_counted_and_never_taken() {
    let romm = Romm::default();
    let auto_raw = moment("romm 5.5.2 auto state");
    let slot0_raw = moment("romm 5.5.2 manual slot 0");
    let mgba_raw = moment("romm 5.5.2 mgba state");
    romm.snapshot_state_blobs.lock().unwrap().insert(901, auto_raw.clone());
    romm.snapshot_state_blobs.lock().unwrap().insert(902, slot0_raw.clone());
    romm.snapshot_state_blobs.lock().unwrap().insert(903, mgba_raw.clone());

    let make_detail = |save_bytes: Option<&[u8]>, states_obj: serde_json::Value| {
        let save_json = save_bytes.map(|b| {
            serde_json::json!({
                "id": 401,
                "file_size_bytes": b.len(),
                "content_hash": crate::md5::hex(b),
                "shape": "SINGLE",
                "format": "native",
            })
        });
        serde_json::json!({
            "id": ROM,
            "is_physical": false,
            "channel_file_id": 101,
            "files": [{ "id": 101, "file_name": "Golden Sun.gba", "file_size_bytes": 1024, "category": "game", "missing_from_fs": false }],
            "user_channels": [{
                "id": "ch-snap-states",
                "label": "default",
                "is_own": true,
                "is_hardcore": false,
                "rom_id": ROM,
                "rom_file_id": 101,
                "created_at": iso(NOW + 100),
                "current_snapshot_id": 500,
                "current": {
                    "id": 500,
                    "parent_snapshot_id": null,
                    "channel_id": "ch-snap-states",
                    "is_hardcore": false,
                    "created_at": iso(NOW + 500),
                    "save": save_json,
                    "states": states_obj
                }
            }]
        })
    };

    let never = |p: &Pocket, save: &str, n: usize| {
        let yes = || true;
        let rep = before_start_report(&p.ctx(&romm, &yes), ROM, None, "gpsp", &p.moments("gpsp"), None, save, &AtomicBool::new(false));
        assert_eq!((rep.down, rep.foreign_states), (Down::Skipped(Skip::NoneForCore { others: Vec::new() }), n));
        assert!(p.continue_bytes("gpsp").is_none());
    };
    // 1. Snapshot has both `"auto"` and `"0"` under `"gpSP"` (mixed case), with the save here: neither comes.
    *romm.rom_detail.lock().unwrap() = Some(make_detail(
        Some(SAVE),
        serde_json::json!({
            "gpSP": {
                "0": { "id": 902, "file_name": "0.state", "file_size_bytes": slot0_raw.len(), "content_hash": crate::md5::hex(&slot0_raw), "updated_at": iso(NOW + 500), "missing_from_fs": false },
                "auto": { "id": 901, "file_name": "auto.state", "file_size_bytes": auto_raw.len(), "content_hash": crate::md5::hex(&auto_raw), "updated_at": iso(NOW + 500), "missing_from_fs": false }
            }
        }),
    ));
    never(&Pocket::new(true), &save_word(Some(b"different save")), 2);
    never(&Pocket::new(true), &save_word(Some(SAVE)), 2);

    // 2. Snapshot has only manual slot `"0"`.
    *romm.rom_detail.lock().unwrap() = Some(make_detail(
        Some(SAVE),
        serde_json::json!({
            "gpsp_libretro": {
                "0": { "id": 902, "file_name": "0.state", "file_size_bytes": slot0_raw.len(), "content_hash": crate::md5::hex(&slot0_raw), "updated_at": iso(NOW + 500), "missing_from_fs": false }
            }
        }),
    ));
    never(&Pocket::new(true), &save_word(Some(SAVE)), 1);

    // 3. State-only snapshot (`save: null`), no battery save here either.
    *romm.rom_detail.lock().unwrap() = Some(make_detail(
        None,
        serde_json::json!({
            "gpsp": {
                "auto": { "id": 901, "file_name": "auto.state", "file_size_bytes": auto_raw.len(), "content_hash": crate::md5::hex(&auto_raw), "missing_from_fs": false }
            }
        }),
    ));
    never(&Pocket::new(true), NO_SAVE, 1);
    assert_eq!(romm.downloads.load(Ordering::Relaxed), 0, "no bank state is ever downloaded");

    // 4. Incompatible core in snapshot bank (`"mGBA"` only while Brick runs `"gpsp"`): never loads, reports `others: ["mgba"]`.
    *romm.rom_detail.lock().unwrap() = Some(make_detail(
        Some(SAVE),
        serde_json::json!({
            "mGBA": {
                "auto": { "id": 903, "file_name": "auto.state", "file_size_bytes": mgba_raw.len(), "content_hash": crate::md5::hex(&mgba_raw), "missing_from_fs": false }
            }
        }),
    ));
    let p4 = Pocket::new(true);
    assert_eq!(p4.start(&romm, "gpsp", None, SAVE), Down::Skipped(Skip::NoneForCore { others: vec!["mgba".into()] }));
    assert!(p4.continue_bytes("gpsp").is_none());
}

/// Core normalization & matching: case differences (`gpSP`), libretro suffixes (`_libretro.so`, `_libretro_android.so`,
/// `.dll`), separate `core` metadata (`emulator: "RetroArch", core: "gpsp"`), and exact RetroArch/RomM core aliases
/// (`mednafen_pce_fast` <-> `beetle_pce_fast`, `PCSX-ReARMed` <-> `pcsx_rearmed`, `melonDS DS` <-> `melondsds`,
/// `FinalBurn Neo` <-> `fbneo`, `Genesis Plus GX` <-> `genesis_plus_gx`) all match cleanly, while state-incompatible
/// cores NEVER alias. Uploads also tag `&core={core}` alongside `&emulator={core}`.
#[test]
fn state_core_casing_aliases_and_upload_core_query_param() {
    assert_eq!(canonical_core("gpSP"), "gpsp");
    assert_eq!(canonical_core("gpsp_libretro.so"), "gpsp");
    assert_eq!(canonical_core("gpsp_libretro_android.so"), "gpsp");
    assert_eq!(canonical_core("mGBA_libretro.dll"), "mgba");
    assert_eq!(canonical_core("mednafen_pce_fast"), canonical_core("Beetle PCE Fast"));
    assert_eq!(canonical_core("PCSX-ReARMed"), canonical_core("pcsx_rearmed"));
    assert_eq!(canonical_core("melonDS DS"), canonical_core("melondsds"));
    assert_eq!(canonical_core("FinalBurn Neo"), canonical_core("fbneo"));
    assert_eq!(canonical_core("Genesis Plus GX"), canonical_core("genesis_plus_gx"));
    assert_ne!(canonical_core("mgba"), canonical_core("gpsp"));
    assert_ne!(canonical_core("picodrive"), canonical_core("genesis_plus_gx"));
    assert_ne!(canonical_core("melonds"), canonical_core("melondsds"));
    assert_ne!(canonical_core("nestopia"), canonical_core("fceumm"));

    // `/api/states` row with `emulator: "RetroArch"` + `core: "mednafen_pce_fast_libretro.so"` and uppercase filename
    // matches pocket-ui running `"beetle_pce_fast"`.
    let romm = Romm::default();
    let raw = moment("pce state from retroarch");
    let labels = vec![
        format!("{PLAYED}{}", romm_saves::iso_utc(NOW + 500)),
        format!("{STATE_MD5}{}", crate::md5::hex(&raw)),
        format!("{SAVE_MD5}{}", save_word(Some(SAVE))),
    ];
    romm.rows.lock().unwrap().push(Row {
        id: 50,
        rom: ROM,
        file_name: file_name("BEETLE_PCE_FAST"),
        emulator: Some("RetroArch".into()),
        bytes: raw.clone(),
        updated: NOW + 500,
        labels,
        said_size: None,
    });
    romm.row_cores.lock().unwrap().insert(50, "mednafen_pce_fast_libretro.so".into());
    let p = Pocket::new(true);
    assert_eq!(p.start(&romm, "beetle_pce_fast", None, SAVE), Down::Came);
    assert_eq!(crate::state_file::read(&p.auto("beetle_pce_fast")).unwrap(), raw);

    // Upload names pocket-core as both `emulator` and `core` (RomM's player in the browser would boot a state that names
    // its core with that core's other build): the core is in the file name.
    let romm_up = Romm::default();
    let a = Pocket::new(true);
    a.quit("gpsp", &moment("upload carries core"), NOW + 200);
    assert_eq!(a.after_game(&romm_up, "gpsp", NOW + 100, SAVE, true), Up::Sent);
    let up_url = romm_up.last_upload_url.lock().unwrap().clone().unwrap();
    assert_eq!(query(&up_url, "emulator"), Some(ROMM_RUNNER));
    assert_eq!(query(&up_url, "core"), Some(ROMM_RUNNER));
    assert_eq!(romm_up.row("gpsp").map(|r| r.file_name), Some(file_name("gpsp")));
}

/// 1) When no local Continue file exists on disk (e.g. battery save restore parked it, or after switching cores),
///    a stale `recents` mark from an earlier core must NOT block pulling RomM's Continue with `Skip::OtherMaker`.
///    When a real local Continue file from another core IS on disk, `Skip::OtherMaker` must still protect it.
/// 2) Unlabelled/unmanaged states on RomM (e.g. RetroArch manual states in `/api/states`) are NOT blindly loaded,
///    AND `before_start_report` reports `foreign_states > 0` so manual sync warns honestly instead of saying "Up to date".
#[test]
fn stale_recents_mark_without_local_continue_never_blocks_pull_and_foreign_states_are_reported() {
    // 1. Stale `recents` mark (`beside = false`) without a local Continue file on disk.
    let romm = Romm::default();
    let uploader = Pocket::new(true);
    uploader.quit("gpsp", &moment("romm gpsp continue"), NOW + 500);
    assert_eq!(uploader.after_game(&romm, "gpsp", NOW + 400, SAVE, true), Up::Sent);

    let brick = Pocket::new(false);
    let stale_other_core_mark = brick.mark("mgba");
    assert!(!brick.auto("gpsp").exists(), "no local Continue file exists yet");
    assert_eq!(
        brick.start(&romm, "gpsp", Some(&stale_other_core_mark), SAVE),
        Down::Came,
        "stale recents mark without a local Continue file must not block pulling RomM's Continue",
    );
    assert_eq!(crate::state_file::read(&brick.auto("gpsp")).unwrap(), moment("romm gpsp continue"));

    // Contrast: when a local Continue file IS on disk (owned by `mgba`), `Skip::OtherMaker` MUST still protect it.
    let protected = Pocket::new(false);
    protected.quit("gpsp", &moment("local state owned by mgba"), NOW + 100);
    let other_mark = protected.mark("mgba");
    assert_eq!(
        protected.start(&romm, "gpsp", Some(&other_mark), SAVE),
        Down::Skipped(Skip::OtherMaker),
        "real local Continue owned by another core must still be protected",
    );

    // 2. Unmanaged/foreign states in `/api/states`: never loaded blindly, AND surfaced via `foreign_states`.
    let romm_foreign = Romm::default();
    romm_foreign.add_foreign("Golden Sun.state", "RetroArch", b"raw-retroarch-manual-state");
    let dev = Pocket::new(true);
    let yes = || true;
    let rep = before_start_report(
        &dev.ctx(&romm_foreign, &yes),
        ROM,
        None,
        "gpsp",
        &dev.moments("gpsp"),
        None,
        &save_word(Some(SAVE)),
        &AtomicBool::new(false),
    );
    assert_eq!(rep.down, Down::Skipped(Skip::NoneForCore { others: Vec::new() }));
    assert_eq!(rep.foreign_states, 1, "unmanaged foreign state on RomM must be counted");
    assert!(dev.continue_bytes("gpsp").is_none(), "foreign state must not be blindly installed");
    let (line, is_err) = crate::romm_page::manual_sync_line_for(
        &romm_saves::Outcome::Same,
        romm_saves::UnsyncedSaves::None,
        &Up::Nothing,
        Some(&rep),
        true,
    );
    assert_eq!((line.as_str(), is_err), ("Only pocket-ui Continue states sync here.", false));
}

/// A RomM 5.5+ `GET /api/roms/{id}` answer whose `default` channel's current snapshot (made at `created`) holds the
/// battery save `save` (`save_time`: its own time, if any) and the state bank `states`.
fn bank_detail(save: Option<&[u8]>, save_time: Option<u64>, created: u64, states: serde_json::Value) -> serde_json::Value {
    let save_json = save.map(|b| {
        let mut v = serde_json::json!({
            "id": 401, "file_size_bytes": b.len(), "content_hash": crate::md5::hex(b), "shape": "SINGLE", "format": "native",
        });
        if let Some(t) = save_time {
            v["updated_at"] = serde_json::json!(iso(t));
        }
        v
    });
    serde_json::json!({
        "id": ROM, "is_physical": false, "channel_file_id": 101,
        "files": [{ "id": 101, "file_name": "Golden Sun.gba", "file_size_bytes": 1024, "category": "game", "missing_from_fs": false }],
        "user_channels": [{
            "id": "ch-bank", "label": "default", "is_own": true, "is_hardcore": false, "rom_id": ROM, "rom_file_id": 101,
            "created_at": iso(NOW), "current_snapshot_id": 500,
            "current": { "id": 500, "parent_snapshot_id": 499, "channel_id": "ch-bank", "is_hardcore": false,
                         "created_at": iso(created), "save": save_json, "states": states }
        }]
    })
}

/// A RomM 5.5+ snapshot bank holds other programs' states (RomM's player in the browser, RetroArch elsewhere): none
/// replaces the Continue here or lands on a card without one, whatever its time and the snapshot's save, and each is
/// said as a state Continue can't load. A labelled pocket-ui Continue row of the same ID keeps its own words.
#[test]
fn snapshot_bank_states_never_replace_the_continue_here() {
    let romm = Romm::default();
    let old_state = moment("state from an older snapshot");
    romm.snapshot_state_blobs.lock().unwrap().insert(901, old_state.clone());
    let entry = |id: u64, raw: &[u8], time: Option<u64>| {
        let mut v = serde_json::json!({ "id": id, "file_name": "auto.state", "file_size_bytes": raw.len(), "content_hash": crate::md5::hex(raw) });
        if let Some(t) = time {
            v["updated_at"] = serde_json::json!(iso(t));
        }
        v
    };
    // Snapshot 500 at NOW + 5000 with a new battery save; its bank still holds the state of NOW + 100.
    *romm.rom_detail.lock().unwrap() = Some(bank_detail(Some(SAVE), Some(NOW + 5_000), NOW + 5_000, serde_json::json!({ "gpsp": { "auto": entry(901, &old_state, Some(NOW + 100)) } })));

    // 1. A newer Continue here (NOW + 1000) stays.
    let p = Pocket::new(true);
    p.quit("gpsp", &moment("newer continue here"), NOW + 1_000);
    let yes = || true;
    let rep = before_start_report(&p.ctx(&romm, &yes), ROM, None, "gpsp", &p.moments("gpsp"), None, &save_word(Some(SAVE)), &AtomicBool::new(false));
    assert_ne!(rep.down, Down::Came);
    assert_eq!(crate::state_file::read(&p.auto("gpsp")).unwrap(), moment("newer continue here"), "a newer Continue here is never replaced");

    // 2. Nothing here: the inherited state isn't loaded with a newer save it wasn't played with, and it is said.
    let q = Pocket::new(true);
    let rep = before_start_report(&q.ctx(&romm, &yes), ROM, None, "gpsp", &q.moments("gpsp"), None, &save_word(Some(SAVE)), &AtomicBool::new(false));
    assert_eq!(rep.down, Down::Skipped(Skip::NoneForCore { others: Vec::new() }));
    assert_eq!(rep.foreign_states, 1);
    assert!(q.continue_bytes("gpsp").is_none());

    // 3. No time of its own and no `/api/states` row: no time from the snapshot, no save it can be proven to go with.
    *romm.rom_detail.lock().unwrap() = Some(bank_detail(Some(SAVE), None, NOW + 5_000, serde_json::json!({ "gpsp": { "auto": entry(901, &old_state, None) } })));
    let r = Pocket::new(true);
    r.quit("gpsp", &moment("continue here, clock set"), NOW + 1_000);
    assert_ne!(r.start(&romm, "gpsp", None, SAVE), Down::Came);
    assert_eq!(crate::state_file::read(&r.auto("gpsp")).unwrap(), moment("continue here, clock set"));

    // 4. A labelled pocket-ui Continue row of the same ID keeps its own played time and save, never the snapshot's.
    let labelled = Romm::default();
    let raw = moment("labelled continue, other save");
    labelled.rows.lock().unwrap().push(Row {
        id: 901,
        rom: ROM,
        file_name: file_name("gpsp"),
        emulator: Some("gpsp".into()),
        bytes: raw.clone(),
        updated: NOW + 100,
        labels: vec![
            format!("{PLAYED}{}", romm_saves::iso_utc(NOW + 100)),
            format!("{STATE_MD5}{}", crate::md5::hex(&raw)),
            format!("{SAVE_MD5}{}", save_word(Some(b"an older battery save"))),
        ],
        said_size: None,
    });
    *labelled.rom_detail.lock().unwrap() = Some(bank_detail(Some(SAVE), Some(NOW + 5_000), NOW + 5_000, serde_json::json!({ "gpsp": { "auto": entry(901, &raw, Some(NOW + 5_000)) } })));
    let s = Pocket::new(true);
    assert_eq!(s.start(&labelled, "gpsp", None, SAVE), Down::Skipped(Skip::OtherSave));
    assert!(s.continue_bytes("gpsp").is_none());

    // 5. Not even a state made with the snapshot's save, newer play than the Continue here: another build's moment.
    let fresh = moment("state made with this save");
    romm.snapshot_state_blobs.lock().unwrap().insert(902, fresh.clone());
    *romm.rom_detail.lock().unwrap() = Some(bank_detail(Some(SAVE), Some(NOW + 5_000), NOW + 5_000, serde_json::json!({ "gpsp": { "auto": entry(902, &fresh, Some(NOW + 5_000)) } })));
    let t = Pocket::new(true);
    t.quit("gpsp", &moment("older continue here"), NOW + 1_000);
    let rep = before_start_report(&t.ctx(&romm, &yes), ROM, None, "gpsp", &t.moments("gpsp"), None, &save_word(Some(SAVE)), &AtomicBool::new(false));
    assert_eq!((rep.down, rep.foreign_states), (Down::Skipped(Skip::NoneForCore { others: Vec::new() }), 1));
    assert_eq!(crate::state_file::read(&t.auto("gpsp")).unwrap(), moment("older continue here"));
    assert_eq!(romm.downloads.load(Ordering::Relaxed), 0, "no bank state is ever downloaded");
}

/// Conflicting core metadata never loads a state: a `core` that names another core is never outweighed by a matching
/// `emulator` (and the other way round), and a snapshot bank entry whose own `core`/`emulator` (or `/api/states` row)
/// names another core than its bank key is refused (no bank state is ever taken, `snapshot_bank_states_never_replace_the_continue_here`).
/// A frontend's name (RetroArch) names no core.
#[test]
fn conflicting_core_metadata_never_loads_a_state() {
    // 1. `/api/states` row in pocket-ui's own form for gpsp, `emulator: gpsp`, but `core: mgba`.
    let romm = Romm::default();
    let raw = moment("row says gpsp and mgba");
    romm.rows.lock().unwrap().push(Row {
        id: 60,
        rom: ROM,
        file_name: file_name("gpsp"),
        emulator: Some("gpsp".into()),
        bytes: raw.clone(),
        updated: NOW + 500,
        labels: vec![
            format!("{PLAYED}{}", romm_saves::iso_utc(NOW + 500)),
            format!("{STATE_MD5}{}", crate::md5::hex(&raw)),
            format!("{SAVE_MD5}{}", save_word(Some(SAVE))),
        ],
        said_size: None,
    });
    romm.row_cores.lock().unwrap().insert(60, "mgba_libretro.so".into());
    let p = Pocket::new(true);
    assert!(matches!(p.start(&romm, "gpsp", None, SAVE), Down::Skipped(Skip::NoneForCore { .. })));
    assert!(p.continue_bytes("gpsp").is_none());
    // Its `core` alone decides the other way round as well: a start with mgba doesn't take it either.
    let p2 = Pocket::new(true);
    assert!(matches!(p2.start(&romm, "mgba", None, SAVE), Down::Skipped(Skip::NoneForCore { .. })));

    // 2. Snapshot bank entries under `gpsp` whose own metadata names mgba (`core`, or `emulator`): never loaded.
    let bank = Romm::default();
    let st = moment("bank entry with conflicting metadata");
    bank.snapshot_state_blobs.lock().unwrap().insert(910, st.clone());
    for meta in [serde_json::json!({ "core": "mgba" }), serde_json::json!({ "emulator": "mgba_libretro" }), serde_json::json!({ "core": "gpsp", "emulator": "mGBA" })] {
        let mut e = serde_json::json!({ "id": 910, "file_name": "auto.state", "file_size_bytes": st.len(), "content_hash": crate::md5::hex(&st), "updated_at": iso(NOW + 5_000) });
        for (k, v) in meta.as_object().unwrap() {
            e[k] = v.clone();
        }
        *bank.rom_detail.lock().unwrap() = Some(bank_detail(Some(SAVE), Some(NOW + 5_000), NOW + 5_000, serde_json::json!({ "gpsp": { "auto": e } })));
        let q = Pocket::new(true);
        let yes = || true;
        let rep = before_start_report(&q.ctx(&bank, &yes), ROM, None, "gpsp", &q.moments("gpsp"), None, &save_word(Some(SAVE)), &AtomicBool::new(false));
        assert_eq!(rep.down, Down::Skipped(Skip::NoneForCore { others: Vec::new() }), "{meta}");
        assert_eq!(rep.foreign_states, 1, "{meta}: said as a state Continue can't load");
        assert!(q.continue_bytes("gpsp").is_none(), "{meta}");
    }

    // 3. The bank entry's `/api/states` row names mgba: refused too.
    bank.rows.lock().unwrap().push(Row {
        id: 910,
        rom: ROM,
        file_name: "auto.state".into(),
        emulator: Some("RetroArch".into()),
        bytes: st.clone(),
        updated: NOW + 5_000,
        labels: Vec::new(),
        said_size: None,
    });
    bank.row_cores.lock().unwrap().insert(910, "mgba".into());
    let e = serde_json::json!({ "id": 910, "file_name": "auto.state", "file_size_bytes": st.len(), "content_hash": crate::md5::hex(&st), "updated_at": iso(NOW + 5_000) });
    *bank.rom_detail.lock().unwrap() = Some(bank_detail(Some(SAVE), Some(NOW + 5_000), NOW + 5_000, serde_json::json!({ "gpsp": { "auto": e.clone() } })));
    let r = Pocket::new(true);
    assert!(matches!(r.start(&bank, "gpsp", None, SAVE), Down::Skipped(Skip::NoneForCore { .. })));
    assert!(r.continue_bytes("gpsp").is_none());

    // 4. Agreeing metadata with a frontend name (`emulator: RetroArch`, `core: gpsp_libretro`): still another program's
    // state, counted and never taken.
    bank.row_cores.lock().unwrap().insert(910, "gpsp_libretro".into());
    let mut ok_entry = e;
    ok_entry["emulator"] = serde_json::json!("RetroArch");
    ok_entry["core"] = serde_json::json!("gpsp_libretro");
    *bank.rom_detail.lock().unwrap() = Some(bank_detail(Some(SAVE), Some(NOW + 5_000), NOW + 5_000, serde_json::json!({ "gpsp": { "auto": ok_entry } })));
    let s = Pocket::new(true);
    let yes = || true;
    let rep = before_start_report(&s.ctx(&bank, &yes), ROM, None, "gpsp", &s.moments("gpsp"), None, &save_word(Some(SAVE)), &AtomicBool::new(false));
    assert_eq!((rep.down, rep.foreign_states), (Down::Skipped(Skip::NoneForCore { others: Vec::new() }), 1));
    assert!(s.continue_bytes("gpsp").is_none());
}

/// Continue on a game of several files. pocket-ui's own Continue rows (`/api/states`, with its labels) without a file
/// label stay scoped by game, core and the in-game save they were played with (one that names its file:
/// `continue_of_another_disc_never_lands_on_the_launched_one`). Snapshot bank states belong to one game file's
/// channel: when the launched file of a game of several game files is unknown, no disc's bank is read; when it is known,
/// its bank's states are counted as states Continue can't load and never taken.
#[test]
fn multi_disc_bank_states_are_counted_only_for_the_launched_file() {
    let romm = Romm::default();
    let disc2 = moment("disc 2 state");
    romm.snapshot_state_blobs.lock().unwrap().insert(920, disc2.clone());
    let entry = serde_json::json!({ "id": 920, "file_name": "auto.state", "file_size_bytes": disc2.len(), "content_hash": crate::md5::hex(&disc2), "updated_at": iso(NOW + 5_000) });
    let detail = |channel_file_id: Option<u64>| {
        serde_json::json!({
            "id": ROM, "is_physical": false, "channel_file_id": channel_file_id,
            "files": [
                { "id": 101, "file_name": "Game (Disc 1).cue", "file_size_bytes": 120, "category": "game" },
                { "id": 202, "file_name": "Game (Disc 2).cue", "file_size_bytes": 120, "category": "game" }
            ],
            "user_channels": [{
                "id": "ch-disc2", "label": "default", "is_own": true, "is_hardcore": false, "rom_id": ROM, "rom_file_id": 202,
                "created_at": iso(NOW), "current_snapshot_id": 600,
                "current": { "id": 600, "channel_id": "ch-disc2", "is_hardcore": false, "created_at": iso(NOW + 5_000),
                             "save": { "id": 402, "file_size_bytes": SAVE.len(), "content_hash": crate::md5::hex(SAVE), "updated_at": iso(NOW + 5_000) },
                             "states": { "gpsp": { "auto": entry.clone() } } }
            }]
        })
    };
    // The launched file unknown: Disc 2's bank is not read.
    *romm.rom_detail.lock().unwrap() = Some(detail(None));
    let p = Pocket::new(true);
    let rep = start_from(&p, &romm, None, SAVE);
    assert_eq!((rep.down, rep.foreign_states), (Down::Skipped(Skip::NoneForCore { others: Vec::new() }), 0));
    assert!(p.continue_bytes("gpsp").is_none());
    // Disc 2 launched (`channel_file_id` names it): its bank's state is said, never taken.
    *romm.rom_detail.lock().unwrap() = Some(detail(Some(202)));
    let q = Pocket::new(true);
    let rep = start_from(&q, &romm, None, SAVE);
    assert_eq!((rep.down, rep.foreign_states), (Down::Skipped(Skip::NoneForCore { others: Vec::new() }), 1));
    assert!(q.continue_bytes("gpsp").is_none());
    assert_eq!(romm.downloads.load(Ordering::Relaxed), 0);
}

/// `before_start_report` with the launched file `rom_file`.
fn start_from(p: &Pocket, romm: &Romm, rom_file: Option<&romm_saves::RomFileHint>, save: &[u8]) -> DownReport {
    let yes = || true;
    before_start_report(&p.ctx(romm, &yes), ROM, rom_file, "gpsp", &p.moments("gpsp"), None, &save_word(Some(save)), &AtomicBool::new(false))
}

/// The state bank (`GET /api/roms/{id}`) couldn't be read (no answer, a server error, signed out) while `/api/states`
/// answered with nothing newer: the Continue sync waits and says why, never "Up to date" without the bank. A game RomM
/// doesn't list (404) or a RomM before save channels still has no bank to read.
#[test]
fn a_state_bank_that_cant_be_read_is_never_up_to_date() {
    let p = Pocket::new(true);
    for (code, failure) in [(0u16, Failure::Unreachable), (503, Failure::Server(503)), (401, Failure::SignedOut)] {
        let romm = Romm::default();
        romm.rom_detail_fails.store(u64::from(code) + 1, Ordering::Relaxed);
        let rep = start_from(&p, &romm, None, SAVE);
        assert_eq!(rep.down, Down::Waiting(failure.clone()), "status {code}");
        let (line, is_err) =
            crate::romm_page::manual_sync_line_for(&romm_saves::Outcome::Same, romm_saves::UnsyncedSaves::None, &Up::Nothing, Some(&rep), true);
        assert_eq!((line, is_err), (failure.words(), true), "status {code}");
    }
    // No bank on RomM to read: nothing newer, up to date as before.
    let romm = Romm::default();
    let rep = start_from(&p, &romm, None, SAVE);
    assert_eq!(rep.down, Down::Skipped(Skip::NoneForCore { others: Vec::new() }));
    let (line, is_err) =
        crate::romm_page::manual_sync_line_for(&romm_saves::Outcome::Same, romm_saves::UnsyncedSaves::None, &Up::Nothing, Some(&rep), true);
    assert_eq!((line.as_str(), is_err), ("Up to date", false));
}

/// A Continue of a game of several files names the file it was played from: a start of another disc (same core, same
/// in-game save) never takes it, nor that disc's bank when it lists the same state; the same disc does. One without the
/// label (sent before, or a game of one file) stays the game's.
#[test]
fn continue_of_another_disc_never_lands_on_the_launched_one() {
    let disc = |id: u64, n: u8| romm_saves::RomFileHint { file_id: Some(id), file_name: Some(format!("Game (Disc {n}).cue")), size: None, md5: None };
    let (disc1, disc2) = (disc(101, 1), disc(202, 2));
    let romm = Romm::default();
    let a = Pocket::new(true);
    a.quit("gpsp", &moment("disc 2"), NOW + 100);
    note_session(&a.data, ROM, "gpsp", &a.moments("gpsp"), NOW);
    let yes = || true;
    assert_eq!(send_pending_for(&a.ctx(&romm, &yes), ROM, Some(&disc2), &|c| Some(a.moments(c)), &save_word(Some(SAVE)), true), Up::Sent);
    let row = romm.row("gpsp").unwrap();
    assert!(row.labels.contains(&format!("{FILE_ID}202")), "{:?}", row.labels);

    // Disc 1 started on another Pocket: RomM keeps disc 2's Continue, and says it has one Continue can't load.
    let b = Pocket::new(true);
    let rep = start_from(&b, &romm, Some(&disc1), SAVE);
    assert_eq!(rep.down, Down::Skipped(Skip::NoneForCore { others: Vec::new() }));
    assert_eq!(rep.foreign_states, 1);
    assert!(b.continue_bytes("gpsp").is_none());

    // Disc 1's own channel bank lists that very state: still not disc 1's.
    let entry = serde_json::json!({ "id": row.id, "file_name": file_name("gpsp"), "file_size_bytes": row.bytes.len(),
        "content_hash": crate::md5::hex(&row.bytes), "updated_at": iso(NOW + 5_000), "core": "gpsp" });
    *romm.rom_detail.lock().unwrap() = Some(serde_json::json!({
        "id": ROM, "is_physical": false,
        "files": [
            { "id": 101, "file_name": "Game (Disc 1).cue", "file_size_bytes": 120, "category": "game" },
            { "id": 202, "file_name": "Game (Disc 2).cue", "file_size_bytes": 120, "category": "game" }
        ],
        "user_channels": [{
            "id": "ch-disc1", "label": "default", "is_own": true, "is_hardcore": false, "rom_id": ROM, "rom_file_id": 101,
            "created_at": iso(NOW), "current_snapshot_id": 600,
            "current": { "id": 600, "channel_id": "ch-disc1", "is_hardcore": false, "created_at": iso(NOW + 5_000),
                         "save": { "id": 402, "file_size_bytes": SAVE.len(), "content_hash": crate::md5::hex(SAVE), "updated_at": iso(NOW + 5_000) },
                         "states": { "gpsp": { "auto": entry } } }
        }]
    }));
    let rep = start_from(&b, &romm, Some(&disc1), SAVE);
    assert_eq!(rep.down, Down::Skipped(Skip::NoneForCore { others: Vec::new() }));
    assert!(b.continue_bytes("gpsp").is_none());
    *romm.rom_detail.lock().unwrap() = None;

    // Disc 2 started: it comes.
    let c = Pocket::new(true);
    assert_eq!(start_from(&c, &romm, Some(&disc2), SAVE).down, Down::Came);
    assert_eq!(crate::state_file::read(&c.auto("gpsp")).unwrap(), moment("disc 2"));

    // A Continue without the file label (sent before it, or of a game of one file): taken as before.
    let romm = Romm::default();
    a.quit("gpsp", &moment("no disc named"), NOW + 300);
    assert_eq!(a.after_game(&romm, "gpsp", NOW + 200, SAVE, true), Up::Sent);
    assert!(!romm.row("gpsp").unwrap().labels.iter().any(|l| l.starts_with(FILE_ID)));
    let d = Pocket::new(true);
    assert_eq!(start_from(&d, &romm, Some(&disc1), SAVE).down, Down::Came);
    assert_eq!(crate::state_file::read(&d.auto("gpsp")).unwrap(), moment("no disc named"));
}

/// RomM's player in the browser picks the states it offers for its core `ejs_core` (EmulatorJS's core, named as
/// pocket-core names it): RomM 5.4 one whose `emulator` is empty or that core, RomM 5.5.2 one whose `core` (else its
/// `emulator`) is empty or names it, case aside. An offered state that is the newest progress is also what RomM 5.5.2
/// boots into by itself.
fn browser_offers(emulator: Option<&str>, core_field: Option<&str>, ejs_core: &str) -> bool {
    fn set(v: Option<&str>) -> Option<&str> {
        v.filter(|v| !v.is_empty())
    }
    let romm_54 = set(emulator).is_none_or(|e| e == ejs_core);
    let romm_552 = set(core_field).or(set(emulator)).is_none_or(|w| w.eq_ignore_ascii_case(ejs_core));
    romm_54 || romm_552
}

/// RetroArch's state container as RomM's player in the browser saves a state: "RASTATE", version 1, the core's bytes as
/// its `MEM ` section, an `END ` section.
fn rastate(core_bytes: &[u8]) -> Vec<u8> {
    let mut v = b"RASTATE\x01MEM ".to_vec();
    v.extend_from_slice(&(core_bytes.len() as u32).to_le_bytes());
    v.extend_from_slice(core_bytes);
    v.resize(v.len().div_ceil(8) * 8, 0);
    v.extend_from_slice(b"END \0\0\0\0");
    v
}

/// A tester's report (Game Boy, Gambatte): a Continue pocket-ui sent to RomM was picked in RomM's player in the browser,
/// which said "State loaded from server" while the game started at its title screen. The browser's Gambatte is another
/// build and takes only states of its own size (35029 bytes against pocket-core's 35074): it refused the moment, and
/// RomM says it loaded whatever the core answers. The other way the same: a state the browser made (in RetroArch's
/// container, of the other build) that a start took from RomM's state bank was refused by pocket-core, after the start
/// had said "Continue from RomM".
///
/// With a real core (the stub core, `libretro::build_stub_core`, which like Gambatte loads only a state of its own size)
/// and its other build in the browser: a Continue goes up as pocket-core kept it, and wherever RomM's player would offer
/// it, its core must load it. On another Pocket (its card without the Continue) the sync brings it back and the real start
/// (`libretro::Core::resume`) continues from exactly those bytes. A state of the browser build in RomM's bank is never
/// taken: the Pocket's own Continue stays and the start continues from it; the sync says RomM has states Continue can't
/// load. A Continue an earlier version sent under the core's name gets the new names at its next upload.
#[test]
fn a_continue_on_romm_is_only_offered_where_it_loads_and_comes_back_whole_to_pocket_core() {
    use crate::libretro::{resume_at, Core, Resume};
    let _globals = crate::libretro::core_test_globals();
    let cores = tempfile::tempdir().unwrap();
    let pocket_core = crate::libretro::build_stub_core(cores.path(), "gambatte_libretro.so", &[]);
    std::fs::create_dir_all(cores.path().join("browser")).unwrap();
    let browser_core = crate::libretro::build_stub_core(&cores.path().join("browser"), "gambatte_libretro.so", &["-DEXTRA_STATE=45"]);
    let saves = |p: &Pocket| {
        let d = p.dir.path().join("saves");
        std::fs::create_dir_all(&d).unwrap();
        d
    };
    let load = |core: &Path, p: &Pocket| Core::load(core, &p.moments("gambatte").rom, p.dir.path(), &saves(p), &[]).unwrap();

    // The browser build of the core plays the game a while and keeps a state (in RetroArch's container).
    let browser = load(&browser_core, &Pocket::new(true));
    for _ in 0..7 {
        browser.run(0);
    }
    let browser_state = rastate(&browser.save_state().unwrap());
    drop(browser);

    for earlier_upload in [false, true] {
        let romm = Romm::default();
        if earlier_upload {
            // 0.11.1-beta.1 sent it under the core's name: `emulator` and (RomM 5.5.2) `core` "gambatte".
            romm.rows.lock().unwrap().push(Row { id: 40, rom: ROM, file_name: file_name("gambatte"), emulator: Some("gambatte".into()), bytes: moment("beta"), updated: NOW, labels: Vec::new(), said_size: None });
            romm.row_cores.lock().unwrap().insert(40, "gambatte".into());
            romm.next.store(40, Ordering::Relaxed);
        }

        // Pocket A plays with pocket-core and quits: its Continue and its in-game save on the card.
        let a = Pocket::new(true);
        let mut core = load(&pocket_core, &a);
        assert_eq!(resume_at(&mut core, &a.auto("gambatte")), Resume::NoState);
        for _ in 0..30 {
            core.run(0);
        }
        core.write_sram().unwrap();
        let kept = core.save_state().unwrap();
        drop(core);
        a.quit("gambatte", &kept, NOW + 100);
        let srm = std::fs::read(saves(&a).join("Golden Sun.srm")).unwrap();
        assert_eq!(a.after_game(&romm, "gambatte", NOW, &srm, true), Up::Sent);
        let row = romm.row("gambatte").expect("the Continue is on RomM");
        assert_eq!(row.bytes, kept, "the moment as pocket-core kept it");

        // RomM's player in the browser: whatever it offers to its Gambatte, its Gambatte loads.
        let core_field = romm.row_cores.lock().unwrap().get(&row.id).cloned();
        if browser_offers(row.emulator.as_deref(), core_field.as_deref(), "gambatte") {
            let browser = load(&browser_core, &a);
            let loaded = browser.load_state(&row.bytes);
            assert!(
                loaded.is_ok(),
                "RomM's player offers pocket-core's Continue to the browser's Gambatte ({:?}, {:?}), which refuses it ({:?}): \"State loaded from server\" and the title screen (earlier upload: {earlier_upload})",
                row.emulator,
                core_field,
                loaded
            );
        }

        // Pocket B: the same game, its card without that Continue. The sync before the start brings it (the save sync
        // brought the in-game save just before), and the start continues from exactly those bytes.
        let b = Pocket::new(true);
        std::fs::write(saves(&b).join("Golden Sun.srm"), &srm).unwrap();
        assert_eq!(b.start(&romm, "gambatte", None, &srm), Down::Came, "earlier upload: {earlier_upload}");
        let mut core = load(&pocket_core, &b);
        assert_eq!(resume_at(&mut core, &b.auto("gambatte")), Resume::Resumed, "earlier upload: {earlier_upload}");
        assert_eq!(core.save_state().unwrap(), kept, "the very moment A kept");
        drop(core);
    }

    // RomM 5.5.2's state bank holds the browser's state, newer play than the Continue here, with no in-game save.
    let romm = Romm::default();
    romm.snapshot_state_blobs.lock().unwrap().insert(950, browser_state.clone());
    let entry = serde_json::json!({ "id": 950, "file_name": "auto.state", "file_size_bytes": browser_state.len(), "content_hash": crate::md5::hex(&browser_state), "updated_at": iso(NOW + 9_000), "emulator": "gambatte" });
    *romm.rom_detail.lock().unwrap() = Some(bank_detail(None, None, NOW + 9_000, serde_json::json!({ "gambatte": { "auto": entry } })));
    let c = Pocket::new(true);
    let mut core = load(&pocket_core, &c);
    assert_eq!(resume_at(&mut core, &c.auto("gambatte")), Resume::NoState);
    for _ in 0..12 {
        core.run(0);
    }
    let own = core.save_state().unwrap();
    drop(core);
    c.quit("gambatte", &own, NOW + 50);
    let yes = || true;
    let rep = before_start_report(&c.ctx(&romm, &yes), ROM, None, "gambatte", &c.moments("gambatte"), None, NO_SAVE, &AtomicBool::new(false));
    assert_eq!(rep.down, Down::Skipped(Skip::NoneForCore { others: Vec::new() }), "the browser's state never stands in for the Continue");
    assert_eq!(rep.foreign_states, 1, "counted as a state Continue can't load");
    assert_eq!(romm.downloads.load(Ordering::Relaxed), 0);
    let mut core = load(&pocket_core, &c);
    assert_eq!(resume_at(&mut core, &c.auto("gambatte")), Resume::Resumed, "the start continues from the Pocket's own moment");
    assert_eq!(core.save_state().unwrap(), own);
    // What pocket-core's core does with the browser's state: refuses it (the start would have begun at the title screen).
    assert!(core.load_state(&browser_state).is_err());
}

/// RomM's Continue goes through every promise of a writer from outside (`moments::tests::from_outside`).
#[test]
fn a_continue_from_romm_keeps_what_every_writer_from_outside_promises() {
    use crate::moments::tests::from_outside::{check, Route, Source};
    check("RomM", &|set, file| {
        let (romm, p) = (std::sync::Arc::new(Romm::default()), std::rc::Rc::new(Pocket::new(false)));
        let labels = vec![format!("{PLAYED}{}", romm_saves::iso_utc(NOW)), format!("{STATE_MD5}{}", crate::md5::hex(file)), format!("{SAVE_MD5}{}", save_word(Some(SAVE)))];
        romm.rows.lock().unwrap().push(Row { id: 1, rom: ROM, file_name: packed_file_name("gpsp"), emulator: Some("gpsp".into()), bytes: file.to_vec(), updated: NOW, labels, said_size: None });
        let base = p.moments("gpsp").base;
        set(&base);
        let (delivers, played) = (romm.clone(), p.clone());
        Route {
            base,
            data: p.data.clone(),
            rotates: true,
            source: Source::Delivers(Box::new(move |change| *delivers.meanwhile.lock().unwrap() = Some(("fetch", change)))),
            run: Box::new(move || played.start(&romm, "gpsp", Some(&played.mark("gpsp")), SAVE) == Down::Came),
            keep: Box::new(p),
        }
    });
}

/// The player's own process has the game's lock. The launcher ends and starts again while the game runs: what it only
/// remembers says that nobody plays, and still RomM's Continue doesn't come. It does once the player is killed.
#[test]
fn the_lock_outlives_the_launcher() {
    const BASE: &str = "POCKETUI_TEST_PLAYS_AT";
    if let (Some(base), Some(data)) = (std::env::var_os(BASE), std::env::var_os("POCKETUI_DATA")) {
        let _lock = crate::moments::outside::lock(Path::new(&data), Path::new(&base)).unwrap().expect("nobody plays");
        std::fs::write(Path::new(&data).join("plays"), b"").unwrap();
        std::thread::sleep(std::time::Duration::from_secs(600));
        return;
    }
    let romm = Romm::default();
    let (a, mut b) = (Pocket::new(false), Pocket::new(false));
    a.quit("gpsp", &moment("A"), NOW + 100);
    assert_eq!(a.after_game(&romm, "gpsp", NOW, SAVE, true), Up::Sent);
    b.quit("gpsp", &moment("B"), NOW + 10);
    let before = b.files();
    std::fs::create_dir_all(&b.data).unwrap();
    let mut player = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "romm_states::tests::the_lock_outlives_the_launcher", "--nocapture", "--test-threads=1"])
        .env(BASE, b.moments("gpsp").base)
        .env("POCKETUI_DATA", &b.data)
        .stdout(std::process::Stdio::null())
        .spawn()
        .unwrap();
    let until = std::time::Instant::now() + crate::testutil::timeout(std::time::Duration::from_secs(30));
    while !b.data.join("plays").exists() {
        assert!(std::time::Instant::now() < until && player.try_wait().unwrap().is_none(), "the player never started");
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    for launcher in ["the one that started the game", "a new one"] {
        b.gate = Default::default();
        assert!(b.gate.ticket().is_some(), "{launcher}: its own gate says that nobody plays");
        assert_eq!(b.start(&romm, "gpsp", Some(&b.mark("gpsp")), SAVE), Down::Late, "{launcher}");
        assert_eq!(b.files(), before, "{launcher}");
    }
    player.kill().unwrap();
    player.wait().unwrap();
    assert_eq!(b.start(&romm, "gpsp", Some(&b.mark("gpsp")), SAVE), Down::Came);
    assert_eq!(crate::state_file::read(&b.auto("gpsp")).unwrap(), moment("A"));
}

/// Two saves wait for the player's choice: a Continue belongs to one of them, so none goes up or comes down until then.
#[test]
fn no_continue_moves_while_the_save_waits_for_a_choice() {
    use crate::romm_saves::{Base, Conflict, Remote, Why};
    let romm = Romm::default();
    let (a, b) = (Pocket::new(true), Pocket::new(true));
    a.quit("gpsp", &moment("A"), NOW + 100);
    assert_eq!(a.after_game(&romm, "gpsp", NOW, SAVE, true), Up::Sent);
    let version = Remote { save_id: 1, md5: save_word(Some(SAVE)), size: 1, updated: NOW, played: None, device: None, snapshot_id: None, channel_id: None, rom_file_id: None };
    let conflict = Conflict { why: Why::LateUpload, remote: version.clone(), head: version, since: NOW };
    for data in [&a.data, &b.data] {
        crate::romm_saves::update_book(data, |book| {
            book.games.insert(ROM, Base { conflict: Some(Box::new(conflict.clone())), ..Base::default() });
        });
    }
    assert_eq!(b.start(&romm, "gpsp", None, SAVE), Down::Skipped(Skip::OtherSave));
    assert!(b.continue_bytes("gpsp").is_none());
    a.quit("gpsp", &moment("A, later"), NOW + 300);
    assert_eq!(a.after_game(&romm, "gpsp", NOW + 200, SAVE, true), Up::Held);
    assert_eq!(romm.uploads.load(Ordering::Relaxed), 1);

    for data in [&a.data, &b.data] {
        crate::romm_saves::update_book(data, |book| book.games.clear());
    }
    assert_eq!(a.after_game(&romm, "gpsp", NOW + 200, SAVE, true), Up::Sent, "it waited");
    assert_eq!(b.start(&romm, "gpsp", None, SAVE), Down::Came);
    assert_eq!(crate::state_file::read(&b.auto("gpsp")).unwrap(), moment("A, later"));
}

/// The book that would say whether the save waits for a choice can't be read: no Continue moves on a guess. And a choice
/// that comes up while a Continue is on its way holds it before the next step.
#[test]
fn a_continue_is_held_while_nobody_can_say_or_once_a_choice_comes_up() {
    use crate::romm_saves::{Base, Conflict, Remote, Why};
    let romm = Romm::default();
    let (a, b) = (Pocket::new(true), Pocket::new(true));
    a.quit("gpsp", &moment("A"), NOW + 100);
    assert_eq!(a.after_game(&romm, "gpsp", NOW, SAVE, true), Up::Sent);
    a.quit("gpsp", &moment("A, later"), NOW + 300);
    let books = [&a, &b].map(|p| crate::romm_saves::Book::path(&p.data));
    for torn in [true, false] {
        for book in &books {
            std::fs::create_dir_all(book.parent().unwrap()).unwrap();
            if torn { std::fs::write(book, b"{ torn").unwrap() } else { std::fs::create_dir(book).unwrap() }
        }
        assert_eq!(b.start(&romm, "gpsp", None, SAVE), Down::Skipped(Skip::OtherSave), "torn: {torn}");
        assert_eq!(a.after_game(&romm, "gpsp", NOW + 200, SAVE, true), Up::Held, "torn: {torn}");
        for book in &books {
            if torn { std::fs::remove_file(book).unwrap() } else { std::fs::remove_dir(book).unwrap() }
        }
    }
    assert_eq!(romm.uploads.load(Ordering::Relaxed), 1);

    let version = Remote { save_id: 1, md5: save_word(Some(SAVE)), size: 1, updated: NOW, played: None, device: None, snapshot_id: None, channel_id: None, rom_file_id: None };
    let asked = |data: &Path| {
        let mut book = crate::romm_saves::Book::default();
        let conflict = Conflict { why: Why::Other, remote: version.clone(), head: version.clone(), since: NOW };
        book.games.insert(ROM, Base { conflict: Some(Box::new(conflict)), ..Base::default() });
        book.save(data).unwrap();
    };
    // Between the first look and the upload.
    let yes = || true;
    let moments = |c: &str| {
        asked(&a.data);
        Some(a.moments(c))
    };
    assert_eq!(send_pending(&a.ctx(&romm, &yes), ROM, &moments, &save_word(Some(SAVE)), true), Up::Held);
    assert_eq!(romm.uploads.load(Ordering::Relaxed), 1, "nothing went up");
    std::fs::remove_file(&books[0]).unwrap();

    // While it goes up: it gets no labels, and no Pocket takes it.
    let (labels, data) = (romm.labels_put.load(Ordering::Relaxed), a.data.clone());
    let conflict = Conflict { why: Why::Other, remote: version.clone(), head: version.clone(), since: NOW };
    *romm.meanwhile.lock().unwrap() = Some(("upload", Box::new(move || {
        let mut book = crate::romm_saves::Book::default();
        book.games.insert(ROM, Base { conflict: Some(Box::new(conflict)), ..Base::default() });
        book.save(&data).unwrap();
    })));
    assert_eq!(a.after_game(&romm, "gpsp", NOW + 200, SAVE, true), Up::Held);
    assert_eq!(romm.labels_put.load(Ordering::Relaxed), labels);
    assert_ne!(b.start(&romm, "gpsp", None, SAVE), Down::Came);
    std::fs::remove_file(&books[0]).unwrap();
    assert_eq!(a.after_game(&romm, "gpsp", NOW + 200, SAVE, true), Up::Sent, "it waited");
    assert_eq!(b.start(&romm, "gpsp", None, SAVE), Down::Came);
}

#[test]
fn a_continue_stays_held_after_the_damaged_save_book_was_laid_aside() {
    let romm = Romm::default();
    let (a, b) = (Pocket::new(true), Pocket::new(true));
    a.quit("gpsp", &moment("A"), NOW + 100);
    assert_eq!(a.after_game(&romm, "gpsp", NOW, SAVE, true), Up::Sent);
    a.quit("gpsp", &moment("A, later"), NOW + 300);
    for p in [&a, &b] {
        let book = crate::romm_saves::Book::path(&p.data);
        std::fs::create_dir_all(book.parent().unwrap()).unwrap();
        std::fs::write(&book, b"{ torn").unwrap();
        crate::romm_saves::update_book(&p.data, |_| {});
        assert!(serde_json::from_slice::<serde_json::Value>(&std::fs::read(&book).unwrap()).is_ok(), "a new book is there");
    }
    assert_eq!(b.start(&romm, "gpsp", None, SAVE), Down::Skipped(Skip::OtherSave));
    assert_eq!(a.after_game(&romm, "gpsp", NOW + 200, SAVE, true), Up::Held);
    assert_eq!(romm.uploads.load(Ordering::Relaxed), 1);
    // The save syncs of both settled the game.
    for p in [&a, &b] {
        crate::romm_saves::update_book(&p.data, |book| assert!(book.settled.as_mut().unwrap().insert(ROM)));
    }
    assert_eq!(a.after_game(&romm, "gpsp", NOW + 200, SAVE, true), Up::Sent);
    assert_eq!(b.start(&romm, "gpsp", None, SAVE), Down::Came);
}
