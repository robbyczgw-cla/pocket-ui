//! RomM save sync against a RomM of its own (in memory, RomM 5.4's rules as tried on a real one: slot versions, MD5
//! names, 409 for a device that hasn't seen the newest version), with two or three Pockets' folders.

use super::*;
use crate::romm::Answer;
use std::collections::HashMap;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

const ROM: u64 = 7;
const NOW: u64 = 1_796_000_000; // 2026-11

#[derive(Clone)]
struct Version {
    id: u64,
    rom: u64,
    bytes: Vec<u8>,
    updated: u64,
    device: Option<String>,
    labels: Vec<String>,
}

#[derive(Default)]
struct Romm {
    versions: Mutex<Vec<Version>>,
    /// device → rom → the newest version id it has seen.
    seen: Mutex<HashMap<String, HashMap<u64, u64>>>,
    next: AtomicU64,
    clock: AtomicU64,
    offline: AtomicBool,
    /// The next download comes out short.
    cut: AtomicBool,
    /// The next download's bytes are other than RomM's MD5 says.
    garbled: AtomicBool,
    /// Another Pocket saves just before this upload arrives.
    sneak: Mutex<Option<Vec<u8>>>,
    uploads: AtomicU64,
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
    fn tick(&self) -> u64 {
        NOW + self.clock.fetch_add(10, Ordering::Relaxed)
    }

    fn add(&self, rom: u64, bytes: &[u8], device: Option<&str>) -> u64 {
        let id = self.next.fetch_add(1, Ordering::Relaxed) + 1;
        let updated = self.tick();
        self.versions.lock().unwrap().push(Version { id, rom, bytes: bytes.to_vec(), updated, device: device.map(str::to_string), labels: Vec::new() });
        if let Some(d) = device {
            self.seen.lock().unwrap().entry(d.into()).or_default().insert(rom, id);
        }
        id
    }

    fn newest(&self, rom: u64) -> Option<Version> {
        self.versions.lock().unwrap().iter().filter(|v| v.rom == rom).max_by_key(|v| (v.updated, v.id)).cloned()
    }

    fn json(v: &Version) -> serde_json::Value {
        serde_json::json!({
            "id": v.id, "rom_id": v.rom, "file_name": format!("Game [{}].srm", v.id), "file_size_bytes": v.bytes.len(),
            "updated_at": iso(v.updated), "content_hash": crate::md5::hex(&v.bytes), "slot": "autosave",
            "origin_device_id": v.device, "missing_from_fs": false, "device_syncs": [], "labels": v.labels,
        })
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
            ("PUT", p) if p.starts_with("/api/saves/") && p.ends_with("/labels") => {
                let id: u64 = p["/api/saves/".len()..p.len() - "/labels".len()].parse().unwrap();
                let v: serde_json::Value = serde_json::from_str(json.unwrap()).unwrap();
                let labels = v["labels"].as_array().unwrap().iter().map(|l| l.as_str().unwrap().to_string()).collect();
                self.versions.lock().unwrap().iter_mut().find(|x| x.id == id).unwrap().labels = labels;
                ok(serde_json::json!({}))
            }
            ("GET", "/api/saves") => {
                assert_eq!(query(url, "slot"), Some("autosave"));
                let rom: u64 = query(url, "rom_id").unwrap().parse().unwrap();
                // RomM answers every version of the slot; an archival one (no slot) of the same game is not ours.
                let mut list: Vec<serde_json::Value> = self.versions.lock().unwrap().iter().filter(|v| v.rom == rom).map(Self::json).collect();
                list.push(serde_json::json!({"id": 999, "rom_id": rom, "slot": null, "updated_at": iso(NOW + 999_999), "content_hash": "00000000000000000000000000000000", "file_size_bytes": 1}));
                ok(serde_json::Value::Array(list))
            }
            ("GET", p) if p.starts_with("/api/devices/") => {
                let name = match &p["/api/devices/".len()..] {
                    "dev-a" => "pocket-ui (RG35XX Plus)",
                    "dev-b" => "pocket-ui (TrimUI Brick)",
                    "dev-web" => "Firefox",
                    _ => return Answer { status: 404, body: Vec::new() },
                };
                ok(serde_json::json!({ "name": name }))
            }
            _ => Answer { status: 404, body: Vec::new() },
        }
    }

    fn fetch(&self, url: &str, token: &str, part: &Path, size: u64, _stop: &AtomicBool, _progress: &(dyn Fn(u64) + Sync)) -> Fetched {
        if self.offline.load(Ordering::Relaxed) {
            return Fetched::Unreachable;
        }
        assert_eq!(token, "tok");
        let path = url.trim_start_matches("http://romm").split('?').next().unwrap();
        let id: u64 = path.trim_start_matches("/api/saves/").trim_end_matches("/content").parse().unwrap();
        let Some(v) = self.versions.lock().unwrap().iter().find(|v| v.id == id).cloned() else { return Fetched::Status(404) };
        let mut bytes = v.bytes.clone();
        if self.cut.swap(false, Ordering::Relaxed) {
            bytes.truncate(bytes.len() / 2);
        }
        if self.garbled.swap(false, Ordering::Relaxed) {
            bytes[0] ^= 0xff;
        }
        assert!(size == 0 || bytes.len() as u64 <= size);
        std::fs::write(part, &bytes).unwrap();
        // `optimistic`: RomM counts the device as having it when the download starts.
        if let Some(d) = query(url, "device_id") {
            self.seen.lock().unwrap().entry(d.into()).or_default().insert(v.rom, v.id);
        }
        Fetched::Done
    }

    fn upload(&self, url: &str, token: &str, field: &str, _name: &str, file: &Path) -> Answer {
        if self.offline.load(Ordering::Relaxed) {
            return Answer::none();
        }
        assert_eq!((token, field), ("tok", "saveFile"));
        self.uploads.fetch_add(1, Ordering::Relaxed);
        let rom: u64 = query(url, "rom_id").unwrap().parse().unwrap();
        assert_eq!(query(url, "slot"), Some("autosave"));
        let bytes = std::fs::read(file).unwrap();
        assert_eq!(query(url, "content_hash"), Some(crate::md5::hex(&bytes).as_str()), "the MD5 of the bytes sent");
        if let Some(other) = self.sneak.lock().unwrap().take() {
            self.add(rom, &other, Some("dev-b"));
        }
        let device = query(url, "device_id");
        let overwrite = query(url, "overwrite") == Some("true");
        if let (Some(d), false, Some(n)) = (device, overwrite, self.newest(rom)) {
            let seen = self.seen.lock().unwrap().get(d).and_then(|m| m.get(&rom)).copied();
            if seen != Some(n.id) {
                return Answer { status: 409, body: br#"{"detail":"Slot has a newer save since your last sync"}"#.to_vec() };
            }
        }
        // The same bytes as the newest: RomM keeps no second copy.
        if let Some(n) = self.newest(rom).filter(|n| n.bytes == bytes) {
            return Answer { status: 200, body: Self::json(&n).to_string().into_bytes() };
        }
        let id = self.add(rom, &bytes, device);
        let v = self.versions.lock().unwrap().iter().find(|v| v.id == id).cloned().unwrap();
        Answer { status: 200, body: Self::json(&v).to_string().into_bytes() }
    }
}

/// One Pocket: its data folder and its save of the game.
struct Pocket {
    _dir: tempfile::TempDir,
    data: PathBuf,
    place: BackupPlace,
    device: &'static str,
}

impl Pocket {
    fn new(device: &'static str) -> Pocket {
        let dir = tempfile::tempdir().unwrap();
        let data = dir.path().join("data");
        let place = BackupPlace { sram_path: dir.path().join("roms/gba/Golden Sun.srm"), backups: dir.path().join("backups"), states: None };
        Pocket { data, place, device, _dir: dir }
    }

    fn sync(&self, romm: &Romm) -> Outcome {
        self.sync_gated(romm, None)
    }

    fn sync_gated(&self, romm: &Romm, gate: Option<&Gate>) -> Outcome {
        self.sync_with(romm, gate, &|| true)
    }

    fn sync_with(&self, romm: &Romm, gate: Option<&Gate>, wanted: &dyn Fn() -> bool) -> Outcome {
        let open = Gate::default();
        let ctx = Ctx { net: romm, server: "http://romm", token: "tok", device_id: Some(self.device), data_dir: &self.data, emulator: "pocket-ui", wanted, gate: gate.unwrap_or(&open) };
        sync_game(&ctx, ROM, &self.place)
    }

    /// Plays: the save is `bytes`, written at `time`.
    fn play(&self, bytes: &[u8], time: u64) {
        std::fs::create_dir_all(self.place.sram_path.parent().unwrap()).unwrap();
        std::fs::write(&self.place.sram_path, bytes).unwrap();
        let f = std::fs::File::options().write(true).open(&self.place.sram_path).unwrap();
        f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(time)).unwrap();
    }

    fn save(&self) -> Option<Vec<u8>> {
        std::fs::read(&self.place.sram_path).ok()
    }

    /// Every save kept aside in the backups.
    fn kept(&self) -> Vec<Vec<u8>> {
        let mut out = Vec::new();
        for day in std::fs::read_dir(self.place.backups.join("romm")).into_iter().flatten().flatten() {
            for f in std::fs::read_dir(day.path()).unwrap().flatten() {
                out.push(std::fs::read(f.path()).unwrap());
            }
        }
        out
    }
}

fn base(md5: &str, id: u64) -> Base {
    Base { md5: md5.into(), id, ..Base::default() }
}

fn server(md5: &str, id: u64) -> ServerSave {
    ServerSave { id, md5: Some(md5.into()), size: 1, updated: NOW, device: None, played: None }
}

#[test]
fn deciding_by_what_changed_since_the_last_agreed_version() {
    let b = base("aa", 1);
    assert_eq!(decide(None, None, None), Step::Nothing);
    assert_eq!(decide(Some("aa"), None, None), Step::Send, "RomM has none: ours goes up");
    assert_eq!(decide(None, Some(&b), Some(&server("aa", 1))), Step::Fetch, "none here: RomM's comes down");
    assert_eq!(decide(Some("aa"), Some(&b), Some(&server("aa", 1))), Step::Nothing);
    assert_eq!(decide(Some("cc"), None, Some(&server("cc", 4))), Step::Nothing, "the same bytes, never synced before");
    assert_eq!(decide(Some("aa"), Some(&b), Some(&server("bb", 2))), Step::Fetch, "only RomM's changed");
    assert_eq!(decide(Some("bb"), Some(&b), Some(&server("aa", 1))), Step::Send, "only ours changed");
    assert_eq!(decide(Some("bb"), Some(&b), Some(&server("cc", 3))), Step::Apart, "both changed");
    assert_eq!(decide(Some("bb"), None, Some(&server("cc", 3))), Step::Apart, "never agreed and different: both are kept");
    // A server that names no MD5: its version is its id.
    let no_md5 = ServerSave { md5: None, ..server("", 1) };
    assert_eq!(decide(Some("aa"), Some(&b), Some(&no_md5)), Step::Nothing);
    assert_eq!(decide(Some("aa"), Some(&b), Some(&ServerSave { id: 2, ..no_md5 })), Step::Fetch);
}

#[test]
fn a_clock_that_was_never_set_never_wins() {
    assert!(ours_newer(NOW + 1, NOW));
    assert!(!ours_newer(NOW, NOW), "the same second goes to RomM's");
    assert!(!ours_newer(946_684_800 + 500, 946_684_800), "a handheld that thinks it is 2000");
}

#[test]
fn romms_times_are_read() {
    assert_eq!(parse_time("1970-01-01T00:00:00Z"), Some(0));
    assert_eq!(parse_time("2026-12-03T23:14:29+00:00"), Some(1_796_339_669));
    assert_eq!(parse_time("2026-12-03T23:14:29.080817+00:00"), Some(1_796_339_669));
    assert_eq!(parse_time("2026-12-04T00:14:29+01:00"), Some(1_796_339_669));
    assert_eq!(parse_time("2026-12-03 23:14:29"), Some(1_796_339_669));
    assert_eq!(parse_time("yesterday"), None);
    assert_eq!(parse_time(&iso(NOW)), Some(NOW));
}

#[test]
fn a_save_goes_up_and_comes_down_on_the_other_pocket() {
    let romm = Romm::default();
    let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
    a.play(b"level 3", NOW);
    assert_eq!(a.sync(&romm), Outcome::Sent);
    assert_eq!(romm.newest(ROM).unwrap().bytes, b"level 3");
    assert_eq!(b.sync(&romm), Outcome::Fetched { from: Some("RG35XX Plus".into()) });
    assert_eq!(b.save().as_deref(), Some(&b"level 3"[..]));
    // Nothing more to do on either side.
    assert_eq!((a.sync(&romm), b.sync(&romm)), (Outcome::Same, Outcome::Same));
    // B plays on; A gets it at its next start, its own save kept aside.
    b.play(b"level 4", NOW + 100);
    assert_eq!(b.sync(&romm), Outcome::Sent);
    assert_eq!(a.sync(&romm), Outcome::Fetched { from: Some("TrimUI Brick".into()) });
    assert_eq!(a.save().as_deref(), Some(&b"level 4"[..]));
    assert_eq!(a.kept(), vec![b"level 3".to_vec()], "the save that was there is kept");
    assert_eq!(romm.versions.lock().unwrap().len(), 2, "RomM keeps both versions");
}

#[test]
fn played_apart_the_newer_wins_and_the_other_is_kept() {
    let romm = Romm::default();
    let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
    a.play(b"start", NOW);
    a.sync(&romm);
    b.sync(&romm);
    // Both play offline.
    a.play(b"A's run", NOW + 50_000);
    b.play(b"B's run", NOW + 60_000);
    // A comes back first: only its own changed, it goes up.
    assert_eq!(a.sync(&romm), Outcome::Sent);
    // B: both changed; B's is newer: it goes up, A's stays on RomM as the older version and is kept on B too (a
    // RomM set to keep one version per slot would drop it).
    assert_eq!(b.sync(&romm), Outcome::KeptOurs);
    assert_eq!(romm.newest(ROM).unwrap().bytes, b"B's run");
    assert!(romm.versions.lock().unwrap().iter().any(|v| v.bytes == b"A's run"), "A's run stays on RomM");
    assert_eq!(b.kept(), vec![b"A's run".to_vec()], "and on B, whatever RomM keeps");
    // A's next start: B's comes down, A's own goes into its backups. Nothing is lost anywhere.
    assert_eq!(a.sync(&romm), Outcome::Fetched { from: Some("TrimUI Brick".into()) });
    assert_eq!(a.save().as_deref(), Some(&b"B's run"[..]));
    assert!(a.kept().contains(&b"A's run".to_vec()));
}

#[test]
fn played_apart_romms_newer_save_comes_and_ours_is_kept() {
    let romm = Romm::default();
    let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
    a.play(b"start", NOW);
    a.sync(&romm);
    b.sync(&romm);
    b.play(b"B's run", NOW + 60_000);
    b.sync(&romm);
    // A played earlier, offline (its time is before B's upload reached RomM).
    a.play(b"A's run", NOW + 5);
    assert_eq!(a.sync(&romm), Outcome::KeptTheirs { from: Some("TrimUI Brick".into()) });
    assert_eq!(a.save().as_deref(), Some(&b"B's run"[..]));
    assert_eq!(a.kept(), vec![b"A's run".to_vec()]);
}

#[test]
fn a_pocket_whose_clock_was_never_set_keeps_romms_save_and_its_own_aside() {
    let romm = Romm::default();
    let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
    a.play(b"start", NOW);
    a.sync(&romm);
    b.sync(&romm);
    a.play(b"A's run", NOW + 10);
    a.sync(&romm);
    b.play(b"B's run", 946_684_800 + 999_999); // a Pocket that thinks it is 2000
    assert_eq!(b.sync(&romm), Outcome::KeptTheirs { from: Some("RG35XX Plus".into()) });
    assert_eq!(b.kept(), vec![b"B's run".to_vec()]);
}

#[test]
fn a_save_made_on_romm_while_ours_went_up_is_two_played_apart() {
    // RomM refuses ours (409) because another Pocket's arrived between our look and our upload.
    let romm = Romm::default();
    let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
    a.play(b"start", NOW);
    a.sync(&romm);
    b.sync(&romm);
    a.play(b"A's run", NOW + 5); // older than the one that sneaks in
    *romm.sneak.lock().unwrap() = Some(b"B's run".to_vec());
    assert_eq!(a.sync(&romm), Outcome::KeptTheirs { from: Some("TrimUI Brick".into()) });
    assert_eq!(a.save().as_deref(), Some(&b"B's run"[..]));
    let mut kept = a.kept();
    kept.sort();
    assert_eq!(kept, vec![b"A's run".to_vec(), b"start".to_vec()], "A's run, and the agreed start kept before the upload");
    assert!(!romm.versions.lock().unwrap().iter().any(|v| v.bytes == b"A's run"), "RomM never took the upload it refused");
}

#[test]
fn a_cut_or_wrong_download_never_replaces_a_save() {
    let romm = Romm::default();
    let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
    a.play(b"the long save of a long game", NOW);
    a.sync(&romm);
    b.play(b"b", NOW - 100_000);
    // B has never synced and has its own: played apart, RomM's newer comes down — but the transfer breaks.
    romm.cut.store(true, Ordering::Relaxed);
    assert_eq!(b.sync(&romm), Outcome::NotFetched(Failure::WrongSize));
    assert_eq!(b.save().as_deref(), Some(&b"b"[..]), "a cut file never takes a save's place");
    romm.garbled.store(true, Ordering::Relaxed);
    assert_eq!(b.sync(&romm), Outcome::NotFetched(Failure::WrongSize));
    assert_eq!(b.save().as_deref(), Some(&b"b"[..]), "nor bytes other than RomM's MD5 says");
    assert!(b.kept().is_empty());
    assert_eq!(b.sync(&romm), Outcome::KeptTheirs { from: Some("RG35XX Plus".into()) });
    assert_eq!(b.kept(), vec![b"b".to_vec()]);
}

#[test]
fn offline_the_save_waits_and_goes_with_the_next_sync() {
    let romm = Romm::default();
    let a = Pocket::new("dev-a");
    a.play(b"one", NOW);
    a.sync(&romm);
    a.play(b"two", NOW + 10);
    romm.offline.store(true, Ordering::Relaxed);
    assert_eq!(a.sync(&romm), Outcome::Waiting(Failure::Unreachable));
    assert_eq!(a.save().as_deref(), Some(&b"two"[..]), "the game plays with its own save");
    assert_eq!(Book::load(&a.data).waiting(), vec![ROM], "it waits, and the page can say so");
    romm.offline.store(false, Ordering::Relaxed);
    assert_eq!(a.sync(&romm), Outcome::Sent);
    assert!(Book::load(&a.data).waiting().is_empty());
    assert_eq!(romm.newest(ROM).unwrap().bytes, b"two");
}

#[test]
fn a_first_save_that_could_not_go_up_waits_too() {
    let romm = Romm::default();
    let a = Pocket::new("dev-a");
    a.play(b"first", NOW);
    romm.offline.store(true, Ordering::Relaxed);
    assert_eq!(a.sync(&romm), Outcome::Waiting(Failure::Unreachable));
    assert_eq!(Book::load(&a.data).waiting(), vec![ROM]);
    romm.offline.store(false, Ordering::Relaxed);
    assert_eq!(a.sync(&romm), Outcome::Sent);
}

#[test]
fn a_game_that_started_before_its_save_came_gets_it_next_time() {
    let romm = Romm::default();
    let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
    a.play(b"from A", NOW);
    a.sync(&romm);
    let gate = Gate::default();
    gate.close();
    assert_eq!(b.sync_gated(&romm, Some(&gate)), Outcome::Late);
    assert_eq!(b.save(), None, "nothing is written while the game may run");
    assert_eq!(b.sync(&romm), Outcome::Fetched { from: Some("RG35XX Plus".into()) });
}

#[test]
fn an_empty_or_missing_save_takes_romms_and_uploads_nothing() {
    let romm = Romm::default();
    let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
    b.play(b"", NOW); // a core made an empty file at the first start
    assert_eq!(b.sync(&romm), Outcome::Same);
    assert_eq!(romm.uploads.load(Ordering::Relaxed), 0);
    a.play(b"real", NOW);
    a.sync(&romm);
    assert_eq!(b.sync(&romm), Outcome::Fetched { from: Some("RG35XX Plus".into()) });
}

#[test]
fn a_save_from_romms_browser_player_comes_with_its_name() {
    let romm = Romm::default();
    romm.add(ROM, b"played in the browser", Some("dev-web"));
    let a = Pocket::new("dev-a");
    assert_eq!(a.sync(&romm), Outcome::Fetched { from: Some("Firefox".into()) });
    // This Pocket's own uploads never name it as where a save came from.
    assert_eq!(device_name(&romm, "http://romm", "tok", "dev-a", Some("dev-a")), None);
}

#[test]
fn the_switch_and_the_pairing_decide_whether_saves_sync() {
    let mut account = crate::romm::Account { server: "http://romm".into(), user: "me".into(), device_id: Some("dev-a".into()), saves: true };
    let mut book = Book::default();
    assert!(enabled(&account, &book), "on by default for a pairing that may keep saves");
    book.on = Some(false);
    assert!(!enabled(&account, &book));
    book.on = Some(true);
    account.saves = false;
    assert!(!enabled(&account, &book), "a read-only pairing never syncs saves");
}

#[test]
fn an_old_account_file_is_a_read_only_pairing() {
    let a: crate::romm::Account = serde_json::from_str(r#"{"server":"http://romm","user":"me","device_id":"d"}"#).unwrap();
    assert!(!a.saves, "paired before 0.9: pair again to sync saves");
}

#[test]
fn a_broken_book_decides_nothing_and_loses_nothing() {
    let romm = Romm::default();
    let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
    a.play(b"A", NOW);
    a.sync(&romm);
    b.play(b"B", NOW + 100);
    b.sync(&romm);
    for (label, bytes) in crate::file_faults::faults(b"{}") {
        if let Some(bytes) = bytes {
            std::fs::write(Book::path(&a.data), bytes).unwrap();
        } else {
            let _ = std::fs::remove_file(Book::path(&a.data));
        }
        // A lost book: A's save and RomM's differ and were never agreed: both are kept, the newer is played.
        let before = a.save().unwrap();
        let o = a.sync(&romm);
        assert!(matches!(o, Outcome::KeptTheirs { .. } | Outcome::Same | Outcome::Fetched { .. }), "{label}: {o:?}");
        let mut all = a.kept();
        all.push(a.save().unwrap());
        assert!(all.contains(&before), "{label}: the save that was there is still somewhere");
    }
}

#[test]
fn history_place_keeps_the_save_there_in_the_game_s_history_first() {
    use crate::save_history as h;
    let d = tempfile::tempdir().unwrap();
    let save_root = d.path().join("roms");
    let history_root = save_root.join("backup").join(h::DIR_NAME);
    let states_dir = save_root.join("savestates");
    let sram = save_root.join("gba/Golden Sun.srm");
    std::fs::create_dir_all(sram.parent().unwrap()).unwrap();
    std::fs::write(&sram, b"ours").unwrap();
    let place = HistoryPlace { history_root: history_root.clone(), save_root: save_root.clone(), states_dir, system: "gba".into(), rom_stem: "Golden Sun".into(), sram_path: sram.clone() };
    if !h::is_under_save_root(&save_root, &sram) {
        eprintln!("skipped: the temp folder is not a plain folder here");
        return;
    }
    place.install(b"RomM's", &|| Ok(())).unwrap();
    assert_eq!(std::fs::read(&sram).unwrap(), b"RomM's");
    let kept: Vec<Vec<u8>> = h::list_entries(&history_root, &save_root, &sram).iter().map(|e| std::fs::read(h::game_dir(&history_root, &save_root, &sram).join(&e.stored)).unwrap()).collect();
    assert!(kept.contains(&b"ours".to_vec()), "the save that was there is in the history: {kept:?}");
    assert_eq!(place.read().unwrap().unwrap().0, b"RomM's");
}

#[test]
fn the_switch_set_between_syncs_is_never_undone_by_one() {
    let romm = Romm::default();
    let a = Pocket::new("dev-a");
    a.play(b"x", NOW);
    a.sync(&romm);
    update_book(&a.data, |b| b.on = Some(false));
    a.play(b"y", NOW + 5);
    a.sync(&romm);
    assert_eq!(Book::load(&a.data).on, Some(false), "a sync keeps the switch as it found it");
}

#[test]
fn an_empty_save_on_romm_is_no_save() {
    let romm = Romm::default();
    romm.add(ROM, b"", Some("dev-b"));
    let a = Pocket::new("dev-a");
    assert_eq!(a.sync(&romm), Outcome::Same, "a 0-byte save on RomM is never downloaded");
    assert_eq!(a.save(), None);

    // When another device holds that 0-byte row and RomM returns 409 on overwrite=false,
    // pocket-ui refuses to force overwrite=true and keeps the local save waiting safely.
    a.play(b"mine", NOW);
    assert_eq!(a.sync(&romm), Outcome::Waiting(Failure::Server(409)));
    assert_eq!(a.save().as_deref(), Some(&b"mine"[..]));

    // When the device itself has seen the slot head (no 409), its save goes up cleanly with overwrite=false.
    let b = Pocket::new("dev-b");
    b.play(b"mine", NOW);
    assert_eq!(b.sync(&romm), Outcome::Sent, "ours goes up cleanly without overwrite=true");
}

#[test]
fn a_409_while_only_this_pocket_changed_never_rolls_back() {
    // The same save was on RomM and this Pocket before they ever synced: they agree, but RomM doesn't know this Pocket
    // has it, and refuses the next upload (409). RomM's newest is still the agreed one: ours goes on top.
    let romm = Romm::default();
    romm.add(ROM, b"same", Some("dev-b"));
    let a = Pocket::new("dev-a");
    a.play(b"same", NOW);
    assert_eq!(a.sync(&romm), Outcome::Same);
    a.play(b"played on", 946_684_800); // a clock that was never set: it must not matter here
    assert_eq!(a.sync(&romm), Outcome::Sent);
    assert_eq!(a.save().as_deref(), Some(&b"played on"[..]), "never RomM's older save over the one just played");
    assert_eq!(romm.newest(ROM).unwrap().bytes, b"played on");
    assert_eq!(a.kept(), vec![b"same".to_vec()], "the agreed version kept before ours went over it (no history here)");
}

#[test]
fn a_game_that_runs_or_starts_closes_the_way_for_every_sync() {
    let romm = Romm::default();
    let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
    a.play(b"from A", NOW);
    a.sync(&romm);
    b.play(b"B's own", NOW - 100_000);
    let gate = Gate::default();
    gate.close();
    assert_eq!(b.sync_gated(&romm, Some(&gate)), Outcome::Late, "played apart, RomM's newer: not while a game runs");
    assert_eq!(b.save().as_deref(), Some(&b"B's own"[..]));
    assert!(b.kept().is_empty(), "nothing touched");
    gate.open();
    assert_eq!(b.sync_gated(&romm, Some(&gate)), Outcome::KeptTheirs { from: Some("RG35XX Plus".into()) });
}

#[test]
fn a_job_from_before_the_switch_went_off_does_nothing() {
    let romm = Romm::default();
    let a = Pocket::new("dev-a");
    a.play(b"x", NOW);
    assert_eq!(a.sync_with(&romm, None, &|| false), Outcome::Same);
    assert_eq!(romm.uploads.load(Ordering::Relaxed), 0);
    assert!(!Book::path(&a.data).exists(), "not even the book is written");
}

#[test]
fn a_save_without_romms_checksum_is_left_alone() {
    let romm = Romm::default();
    let a = Pocket::new("dev-a");
    a.play(b"mine", NOW);
    let ctx_net = NoHash(&romm);
    romm.add(ROM, b"theirs", Some("dev-b"));
    let open = Gate::default();
    let ctx = Ctx { net: &ctx_net, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &a.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert!(matches!(sync_game(&ctx, ROM, &a.place), Outcome::Failed(_)));
    assert_eq!(a.save().as_deref(), Some(&b"mine"[..]));
    assert_eq!(romm.uploads.load(Ordering::Relaxed), 0);
}

/// RomM's list without `content_hash`.
struct NoHash<'a>(&'a Romm);

impl Net for NoHash<'_> {
    fn call(&self, method: &str, url: &str, token: Option<&str>, json: Option<&str>) -> Answer {
        let mut a = self.0.call(method, url, token, json);
        if let Ok(mut v) = serde_json::from_slice::<serde_json::Value>(&a.body) {
            for s in v.as_array_mut().into_iter().flatten() {
                s.as_object_mut().unwrap().remove("content_hash");
            }
            a.body = v.to_string().into_bytes();
        }
        a
    }
    fn fetch(&self, url: &str, token: &str, part: &Path, size: u64, stop: &AtomicBool, progress: &(dyn Fn(u64) + Sync)) -> Fetched {
        self.0.fetch(url, token, part, size, stop, progress)
    }
    fn upload(&self, url: &str, token: &str, field: &str, name: &str, file: &Path) -> Answer {
        self.0.upload(url, token, field, name, file)
    }
}

#[test]
fn a_huge_file_is_never_read_as_a_save() {
    let romm = Romm::default();
    let a = Pocket::new("dev-a");
    a.play(b"", NOW);
    std::fs::File::options().write(true).open(&a.place.sram_path).unwrap().set_len(MAX_SAVE + 1).unwrap();
    assert!(matches!(a.sync(&romm), Outcome::Failed(_)));
    assert_eq!(romm.uploads.load(Ordering::Relaxed), 0);
}

#[test]
fn zones_in_every_form_and_odd_numbers() {
    assert_eq!(parse_time("2026-12-04T00:14:29+0100"), Some(1_796_339_669));
    assert_eq!(parse_time("2026-12-04T00:14:29+01"), Some(1_796_339_669));
    assert_eq!(parse_time("2026-12-03T23:14:29+0530x"), None);
    assert_eq!(parse_time("99999999999999-01-01T00:00:00Z"), None);
    assert_eq!(parse_time("2026-13-01T00:00:00Z"), None);
}

#[test]
fn history_place_refuses_before_it_touches_the_history() {
    use crate::save_history as h;
    let d = tempfile::tempdir().unwrap();
    let save_root = d.path().join("roms");
    let history_root = save_root.join("backup").join(h::DIR_NAME);
    let sram = save_root.join("gba/Golden Sun.srm");
    std::fs::create_dir_all(sram.parent().unwrap()).unwrap();
    std::fs::write(&sram, b"ours").unwrap();
    // Two versions wait for a choice (Syncthing's copy beside the save).
    std::fs::write(save_root.join("gba/Golden Sun.sync-conflict-20261201-101010-ABCDEFG.srm"), b"other").unwrap();
    let place = HistoryPlace { history_root: history_root.clone(), save_root: save_root.clone(), states_dir: save_root.join("savestates"), system: "gba".into(), rom_stem: "Golden Sun".into(), sram_path: sram.clone() };
    assert!(place.install(b"RomM's", &|| Ok(())).is_err());
    assert!(place.keep(b"RomM's").is_err());
    assert_eq!(std::fs::read(&sram).unwrap(), b"ours");
    assert!(h::list_entries(&history_root, &save_root, &sram).is_empty(), "nothing went into the history (nothing made room)");
}

/// A game starts and ends while a sync's download is under way: what that sync saw is old by then, it writes nothing.
struct GameDuring<'a>(&'a Romm, &'a Gate);

impl Net for GameDuring<'_> {
    fn call(&self, method: &str, url: &str, token: Option<&str>, json: Option<&str>) -> Answer {
        self.0.call(method, url, token, json)
    }
    fn fetch(&self, url: &str, token: &str, part: &Path, size: u64, stop: &AtomicBool, progress: &(dyn Fn(u64) + Sync)) -> Fetched {
        self.1.close();
        self.1.open();
        self.0.fetch(url, token, part, size, stop, progress)
    }
    fn upload(&self, url: &str, token: &str, field: &str, name: &str, file: &Path) -> Answer {
        self.0.upload(url, token, field, name, file)
    }
}

#[test]
fn a_sync_that_began_before_a_game_never_writes_after_it() {
    let romm = Romm::default();
    let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
    a.play(b"from A", NOW);
    a.sync(&romm);
    let gate = Gate::default();
    let net = GameDuring(&romm, &gate);
    let ctx = Ctx { net: &net, server: "http://romm", token: "tok", device_id: Some("dev-b"), data_dir: &b.data, emulator: "pocket-ui", wanted: &|| true, gate: &gate };
    assert_eq!(sync_game(&ctx, ROM, &b.place), Outcome::Late);
    assert_eq!(b.save(), None, "the game that ran meanwhile may have saved: nothing over it");
    assert_eq!(b.sync(&romm), Outcome::Fetched { from: Some("RG35XX Plus".into()) }, "the next sync brings it");
}

#[test]
fn a_timestamp_with_odd_letters_is_no_time() {
    assert_eq!(parse_time("2026-12-03T23:14:29+\u{20ac}1"), None);
    assert_eq!(parse_time("2026-12-03T23:14:29+0\u{e9}"), None);
}

#[test]
fn only_romms_own_file_gets_romms_save() {
    let d = tempfile::tempdir().unwrap();
    let data = d.path().join("data");
    let game = d.path().join("gba/Game.gba");
    std::fs::create_dir_all(game.parent().unwrap()).unwrap();
    std::fs::write(&game, b"stock rom").unwrap();
    let stock = crate::md5::hex(b"stock rom");
    let one = |size: u64, md5: Option<&str>| vec![GameFile { path: game.clone(), size: Some(size), md5: md5.map(str::to_string) }];
    assert!(is_romms_file(&data, 7, &one(9, Some(&stock)), &["gba"]), "RomM's bytes");
    assert_eq!(Book::load(&data).files.len(), 1, "remembered: not hashed again");
    // A translation of the same size copied over it by hand: another game.
    std::fs::write(&game, b"hacked rm").unwrap();
    let f = std::fs::File::options().write(true).open(&game).unwrap();
    f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(NOW + 99)).unwrap();
    assert!(!is_romms_file(&data, 7, &one(9, Some(&stock)), &["gba"]), "same size, other bytes");
    assert!(!is_romms_file(&data, 7, &one(10, None), &["gba"]), "other size");
    // Downloaded by this Pocket, but not the bytes RomM lists (a transfer that joined two revisions): never noted as
    // RomM's, so it keeps its own saves.
    let listed = one(9, Some("00000000000000000000000000000000"));
    assert!(!note_romms_file(&data, 8, &listed));
    assert!(!is_romms_file(&data, 8, &listed, &["gba"]));
    // A zipped game: RomM's MD5 is of what is inside, so the download is the proof, as long as RomM's list stays the same.
    let zip = d.path().join("gba/Zipped.zip");
    std::fs::write(&zip, b"PK zipped").unwrap();
    let zipped = vec![GameFile { path: zip.clone(), size: Some(9), md5: Some("00000000000000000000000000000000".into()) }];
    assert!(note_romms_file(&data, 8, &zipped));
    assert!(is_romms_file(&data, 8, &zipped, &["gba"]));
    // Downloaded and RomM's bytes: noted.
    std::fs::write(&game, b"stock rom").unwrap();
    assert!(note_romms_file(&data, 8, &one(9, Some(&stock))));
    std::fs::write(&game, b"hacked rm").unwrap();
    let f = std::fs::File::options().write(true).open(&game).unwrap();
    f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(NOW + 199)).unwrap();
    assert!(!is_romms_file(&data, 8, &one(9, Some(&stock)), &["gba"]), "RomM replaced its file: checked anew (these are other bytes)");
    // A disc: the sheet is RomM's, a track patched (same size): another game.
    let cue = d.path().join("psx/Disc/Disc.cue");
    let bin = d.path().join("psx/Disc/Disc.bin");
    std::fs::create_dir_all(cue.parent().unwrap()).unwrap();
    std::fs::write(&cue, b"FILE Disc.bin").unwrap();
    std::fs::write(&bin, b"patched!").unwrap();
    let disc = vec![
        GameFile { path: cue.clone(), size: Some(13), md5: Some(crate::md5::hex(b"FILE Disc.bin")) },
        GameFile { path: bin.clone(), size: Some(8), md5: Some(crate::md5::hex(b"original")) },
    ];
    assert!(!is_romms_file(&data, 9, &disc, &["cue", "bin"]), "every file of a game counts, not only its start file");
}

#[test]
fn romm_keeping_another_version_on_top_is_said_not_promised() {
    // RomM took the upload but its newest is still another version (5.0 with bytes it had): a save that didn't sync,
    // never "goes up with the next sync" again and again.
    struct OldOnTop<'a>(&'a Romm);
    impl Net for OldOnTop<'_> {
        fn call(&self, m: &str, u: &str, t: Option<&str>, j: Option<&str>) -> Answer {
            self.0.call(m, u, t, j)
        }
        fn fetch(&self, u: &str, t: &str, p: &Path, s: u64, st: &AtomicBool, pr: &(dyn Fn(u64) + Sync)) -> Fetched {
            self.0.fetch(u, t, p, s, st, pr)
        }
        fn upload(&self, _u: &str, _t: &str, _f: &str, _n: &str, _file: &Path) -> Answer {
            Answer { status: 200, body: br#"{"id": 1}"#.to_vec() }
        }
    }
    let romm = Romm::default();
    romm.add(ROM, b"B", Some("dev-b"));
    let a = Pocket::new("dev-a");
    a.play(b"B", NOW);
    a.sync(&romm);
    a.play(b"A", NOW + 10);
    let net = OldOnTop(&romm);
    let open = Gate::default();
    let ctx = Ctx { net: &net, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &a.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert!(matches!(sync_game(&ctx, ROM, &a.place), Outcome::Failed(_)));
    assert_eq!(a.save().as_deref(), Some(&b"A"[..]), "ours stays");
    assert!(Book::load(&a.data).waiting().is_empty(), "no promise of a next sync that can't change it");
}

#[test]
fn a_save_changed_while_its_sync_downloaded_is_never_replaced() {
    // A restore from Older saves (or Syncthing) changes the save while RomM's newer one downloads: nothing written.
    struct Restore<'a>(&'a Romm, &'a Path);
    impl Net for Restore<'_> {
        fn call(&self, m: &str, u: &str, t: Option<&str>, j: Option<&str>) -> Answer {
            self.0.call(m, u, t, j)
        }
        fn fetch(&self, u: &str, t: &str, p: &Path, s: u64, st: &AtomicBool, pr: &(dyn Fn(u64) + Sync)) -> Fetched {
            std::fs::write(self.1, b"restored C").unwrap();
            self.0.fetch(u, t, p, s, st, pr)
        }
        fn upload(&self, u: &str, t: &str, f: &str, n: &str, file: &Path) -> Answer {
            self.0.upload(u, t, f, n, file)
        }
    }
    let romm = Romm::default();
    let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
    a.play(b"A", NOW);
    a.sync(&romm);
    b.sync(&romm);
    a.play(b"B", NOW + 10);
    a.sync(&romm);
    let net = Restore(&romm, &b.place.sram_path);
    let open = Gate::default();
    let ctx = Ctx { net: &net, server: "http://romm", token: "tok", device_id: Some("dev-b"), data_dir: &b.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx, ROM, &b.place), Outcome::Late);
    assert_eq!(b.save().as_deref(), Some(&b"restored C"[..]), "the player's restore stands");
}

#[test]
fn without_a_history_romms_version_is_kept_before_ours_goes_over_it() {
    // Android keeps no earlier versions itself; a RomM set to keep one version would drop the agreed one.
    let romm = Romm::default();
    let a = Pocket::new("dev-a");
    a.play(b"agreed", NOW);
    a.sync(&romm);
    a.play(b"new run", NOW + 10);
    assert_eq!(a.sync(&romm), Outcome::Sent);
    assert_eq!(a.kept(), vec![b"agreed".to_vec()], "the agreed save is kept here too");
}

#[test]
fn the_save_played_last_wins_not_the_one_uploaded_last() {
    // A saves offline at 09:00, B at 10:00; A comes back first and uploads at 11:00. B's run is the newer play.
    let romm = Romm::default();
    let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
    a.play(b"start", NOW);
    a.sync(&romm);
    b.sync(&romm);
    a.play(b"A at 9", NOW + 9 * 3600);
    b.play(b"B at 10", NOW + 10 * 3600);
    romm.clock.store(11 * 3600, Ordering::Relaxed);
    assert_eq!(a.sync(&romm), Outcome::Sent);
    assert!(romm.newest(ROM).unwrap().labels[0].starts_with(PLAYED), "the upload says when it was played");
    assert_eq!(b.sync(&romm), Outcome::KeptOurs, "B played last: its save stays, A's is kept");
    assert_eq!(b.save().as_deref(), Some(&b"B at 10"[..]));
    assert!(b.kept().contains(&b"A at 9".to_vec()));
}

/// A place with a Continue state written at a given time.
struct WithContinue<'a>(&'a BackupPlace, u64);

impl Place for WithContinue<'_> {
    fn read(&self) -> std::io::Result<Option<(Vec<u8>, u64)>> {
        self.0.read()
    }
    fn install(&self, bytes: &[u8], still: &dyn Fn() -> Result<(), String>) -> Result<(), String> {
        self.0.install(bytes, still)
    }
    fn keep(&self, bytes: &[u8]) -> Result<(), String> {
        self.0.keep(bytes)
    }
    fn name(&self) -> String {
        self.0.name()
    }
    fn keeps_history(&self) -> bool {
        false
    }
    fn continue_time(&self) -> Option<u64> {
        Some(self.1)
    }
}

#[test]
fn newer_play_in_a_continue_state_is_never_hidden_by_an_older_romm_save() {
    // A played on after the last sync without an in-game save (its play is in the Continue state, written at quit);
    // B's in-game save on RomM is older than that play: A's battery save and Continue state stay, B's is kept.
    let romm = Romm::default();
    let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
    a.play(b"agreed", NOW);
    a.sync(&romm);
    b.sync(&romm);
    b.play(b"B's save", NOW + 3600);
    b.sync(&romm);
    let later = now_secs() + 7200; // A's Continue state: after the agreement and after B's play
    let open = Gate::default();
    let ctx = Ctx { net: &romm, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &a.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx, ROM, &WithContinue(&a.place, later)), Outcome::KeptAside);
    assert_eq!(a.save().as_deref(), Some(&b"agreed"[..]), "nothing replaced: the Continue state still fits its save");
    assert!(a.kept().contains(&b"B's save".to_vec()), "B's save kept here");
    assert_eq!(romm.newest(ROM).unwrap().bytes, b"B's save", "nothing older sent over it");
    // Passed over on purpose: not asked again until RomM has another save.
    assert_eq!(sync_game(&ctx, ROM, &WithContinue(&a.place, later)), Outcome::Same);
    // An older Continue state than RomM's save: RomM's newer save comes as usual.
    let c = Pocket::new("dev-c");
    c.play(b"agreed", NOW);
    let ctx_c = Ctx { net: &romm, server: "http://romm", token: "tok", device_id: Some("dev-c"), data_dir: &c.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert!(matches!(sync_game(&ctx_c, ROM, &WithContinue(&c.place, NOW + 1)), Outcome::KeptTheirs { .. }));
}

#[test]
fn a_continue_state_that_won_keeps_winning_through_quiet_syncs() {
    // review round 6: after this Pocket's newer Continue state won, a sync with nothing new must not forget that.
    let romm = Romm::default();
    let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
    a.play(b"agreed", NOW);
    a.sync(&romm);
    b.sync(&romm);
    b.play(b"B's save", NOW + 3600);
    b.sync(&romm);
    let later = now_secs() + 7200;
    let open = Gate::default();
    let ctx = Ctx { net: &romm, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &a.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    let place = WithContinue(&a.place, later);
    assert_eq!(sync_game(&ctx, ROM, &place), Outcome::KeptAside);
    for _ in 0..3 {
        assert_eq!(sync_game(&ctx, ROM, &place), Outcome::Same, "quiet syncs change nothing");
    }
    assert_eq!(a.save().as_deref(), Some(&b"agreed"[..]), "the battery save the Continue state belongs to stays");
}

#[test]
fn play_kept_in_continue_before_a_quiet_sync_still_counts_later() {
    // This Pocket quits at "10:00" with new play in its Continue state, the battery save still the agreed one; a quiet
    // sync follows. Then another Pocket uploads a save it played at "09:00": the 10:00 play must win.
    let romm = Romm::default();
    let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
    a.play(b"agreed", NOW);
    a.sync(&romm);
    b.sync(&romm);
    let open = Gate::default();
    let ctx = Ctx { net: &romm, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &a.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    let ten = now_secs() + 3600;
    let place = WithContinue(&a.place, ten);
    assert_eq!(sync_game(&ctx, ROM, &place), Outcome::Same, "the quiet sync after that game");
    b.play(b"B played at 9", ten - 3600);
    b.sync(&romm);
    assert_eq!(sync_game(&ctx, ROM, &place), Outcome::KeptAside, "the later play in the Continue state wins");
    assert_eq!(a.save().as_deref(), Some(&b"agreed"[..]));
    assert!(a.kept().contains(&b"B played at 9".to_vec()));
}

#[test]
fn the_label_says_when_the_battery_save_was_played_not_the_continue_state() {
    let romm = Romm::default();
    let a = Pocket::new("dev-a");
    a.play(b"saved at 9", NOW);
    let open = Gate::default();
    let ctx = Ctx { net: &romm, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &a.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx, ROM, &WithContinue(&a.place, NOW + 7200)), Outcome::Sent);
    let label = romm.newest(ROM).unwrap().labels.iter().find(|l| l.starts_with(PLAYED)).cloned().unwrap();
    assert_eq!(parse_time(label.strip_prefix(PLAYED).unwrap()), Some(NOW), "{label}");
}

#[test]
fn a_label_that_did_not_reach_romm_goes_with_the_next_sync_and_keeps_the_players_own() {
    struct NoLabels<'a>(&'a Romm, &'a AtomicBool);
    impl Net for NoLabels<'_> {
        fn call(&self, m: &str, u: &str, t: Option<&str>, j: Option<&str>) -> Answer {
            if m == "PUT" && self.1.load(Ordering::Relaxed) {
                return Answer::none();
            }
            self.0.call(m, u, t, j)
        }
        fn fetch(&self, u: &str, t: &str, p: &Path, s: u64, st: &AtomicBool, pr: &(dyn Fn(u64) + Sync)) -> Fetched {
            self.0.fetch(u, t, p, s, st, pr)
        }
        fn upload(&self, u: &str, t: &str, f: &str, n: &str, file: &Path) -> Answer {
            self.0.upload(u, t, f, n, file)
        }
    }
    let romm = Romm::default();
    let a = Pocket::new("dev-a");
    a.play(b"x", NOW);
    let dropped = AtomicBool::new(true);
    let net = NoLabels(&romm, &dropped);
    let open = Gate::default();
    let ctx = Ctx { net: &net, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &a.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx, ROM, &a.place), Outcome::Sent);
    assert!(romm.newest(ROM).unwrap().labels.is_empty(), "the label was lost on the way");
    // The player labels it in RomM meanwhile.
    romm.versions.lock().unwrap().last_mut().unwrap().labels = vec!["Before the final boss".into()];
    dropped.store(false, Ordering::Relaxed);
    assert_eq!(sync_game(&ctx, ROM, &a.place), Outcome::Same);
    let labels = romm.newest(ROM).unwrap().labels;
    assert!(labels.contains(&"Before the final boss".to_string()), "{labels:?}");
    assert!(labels.iter().any(|l| l.starts_with(PLAYED)), "{labels:?}");
}

#[test]
fn an_in_game_save_then_more_play_in_continue_is_never_rolled_back() {
    // A case: A saves in-game at 09:30, plays on in its Continue state to 10:00; B's save from 09:45 reaches RomM.
    // A keeps playing from its 10:00 moment (B's is kept aside), and never sends its 09:30 battery save over B's 09:45.
    let romm = Romm::default();
    let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
    let nine = NOW;
    a.play(b"start", nine - 3600);
    a.sync(&romm);
    b.sync(&romm);
    b.play(b"B at 9:45", nine + 45 * 60);
    b.sync(&romm);
    a.play(b"A at 9:30", nine + 30 * 60);
    let open = Gate::default();
    let ctx = Ctx { net: &romm, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &a.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    let o = sync_game(&ctx, ROM, &WithContinue(&a.place, nine + 3600));
    assert_eq!(o, Outcome::KeptAside, "{o:?}");
    assert_eq!(a.save().as_deref(), Some(&b"A at 9:30"[..]), "A's battery save stays under its newer Continue state");
    assert_eq!(romm.newest(ROM).unwrap().bytes, b"B at 9:45", "A's older battery save never went over B's");
    assert!(a.kept().contains(&b"B at 9:45".to_vec()));
}

#[test]
fn no_battery_save_yet_but_newer_continue_play_keeps_romms_aside() {
    let romm = Romm::default();
    romm.add(ROM, b"from the browser", Some("dev-web"));
    let a = Pocket::new("dev-a");
    let open = Gate::default();
    let ctx = Ctx { net: &romm, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &a.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx, ROM, &WithContinue(&a.place, now_secs() + 60)), Outcome::KeptAside);
    assert_eq!(a.save(), None);
    assert_eq!(a.kept(), vec![b"from the browser".to_vec()]);
}

#[test]
fn an_upload_whose_answer_broke_off_never_leaves_an_old_agreement_or_an_unlabelled_save() {
    // RomM takes the upload, the check after it breaks off: the next sync with the same bytes on both sides agrees on
    // them (a restore of the older save later is not undone) and the play time label still goes.
    struct CheckFails<'a>(&'a Romm, &'a AtomicBool);
    impl Net for CheckFails<'_> {
        fn call(&self, m: &str, u: &str, t: Option<&str>, j: Option<&str>) -> Answer {
            if m == "GET" && self.1.swap(false, Ordering::Relaxed) {
                return Answer::none();
            }
            self.0.call(m, u, t, j)
        }
        fn fetch(&self, u: &str, t: &str, p: &Path, s: u64, st: &AtomicBool, pr: &(dyn Fn(u64) + Sync)) -> Fetched {
            self.0.fetch(u, t, p, s, st, pr)
        }
        fn upload(&self, u: &str, t: &str, f: &str, n: &str, file: &Path) -> Answer {
            let a = self.0.upload(u, t, f, n, file);
            self.1.store(true, Ordering::Relaxed); // the next GET (the check) breaks off
            a
        }
    }
    let romm = Romm::default();
    let a = Pocket::new("dev-a");
    a.play(b"X", NOW);
    a.sync(&romm);
    a.play(b"Y", NOW + 10);
    let fail = AtomicBool::new(false);
    let net = CheckFails(&romm, &fail);
    let open = Gate::default();
    let ctx = Ctx { net: &net, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &a.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert!(matches!(sync_game(&ctx, ROM, &a.place), Outcome::Waiting(_)));
    assert_eq!(a.sync(&romm), Outcome::Same);
    assert_eq!(Book::load(&a.data).games[&ROM].md5, crate::md5::hex(b"Y"), "agreed on what both have");
    assert!(romm.newest(ROM).unwrap().labels.iter().any(|l| l.starts_with(PLAYED)), "the owed label went");
    // The player restores X from Older saves: it goes up, nothing undoes it.
    a.play(b"X", NOW + 20);
    assert_eq!(a.sync(&romm), Outcome::Sent);
    assert_eq!(a.save().as_deref(), Some(&b"X"[..]));
}

#[test]
fn an_upload_whose_reply_was_lost_still_gets_its_play_time() {
    struct ReplyLost<'a>(&'a Romm);
    impl Net for ReplyLost<'_> {
        fn call(&self, m: &str, u: &str, t: Option<&str>, j: Option<&str>) -> Answer {
            self.0.call(m, u, t, j)
        }
        fn fetch(&self, u: &str, t: &str, p: &Path, s: u64, st: &AtomicBool, pr: &(dyn Fn(u64) + Sync)) -> Fetched {
            self.0.fetch(u, t, p, s, st, pr)
        }
        fn upload(&self, u: &str, t: &str, f: &str, n: &str, file: &Path) -> Answer {
            let _ = self.0.upload(u, t, f, n, file); // RomM takes it; the answer never arrives
            Answer::none()
        }
    }
    let romm = Romm::default();
    let a = Pocket::new("dev-a");
    a.play(b"X", NOW);
    a.sync(&romm);
    a.play(b"Y", NOW + 600);
    let open = Gate::default();
    let net = ReplyLost(&romm);
    let ctx = Ctx { net: &net, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &a.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert!(matches!(sync_game(&ctx, ROM, &a.place), Outcome::Waiting(_)));
    assert_eq!(a.sync(&romm), Outcome::Same, "both have Y");
    let label = romm.newest(ROM).unwrap().labels.iter().find(|l| l.starts_with(PLAYED)).cloned().expect("the owed label went");
    assert_eq!(parse_time(label.strip_prefix(PLAYED).unwrap()), Some(NOW + 600));
}

#[test]
fn a_save_romm_had_but_could_not_send_is_said() {
    let romm = Romm::default();
    let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
    a.play(b"X", NOW);
    a.sync(&romm);
    b.sync(&romm);
    b.play(b"Y", NOW + 10);
    b.sync(&romm);
    romm.cut.store(true, Ordering::Relaxed);
    assert!(matches!(a.sync(&romm), Outcome::NotFetched(_)));
    assert_eq!(a.save().as_deref(), Some(&b"X"[..]));
}

#[test]
fn impossible_dates_are_no_dates() {
    assert_eq!(parse_time("2026-02-31T12:00:00Z"), None);
    assert!(parse_time("2028-02-29T12:00:00Z").is_some());
    assert_eq!(parse_time("2026-04-31T12:00:00Z"), None);
}

#[test]
fn a_malformed_second_is_no_time() {
    assert_eq!(parse_time("2026-03-02T12:00:NaNZ"), None);
    assert_eq!(parse_time("2026-03-02T12:00:inf"), None);
}

#[test]
fn a_save_restored_back_to_the_agreed_one_waits_no_more() {
    let romm = Romm::default();
    let a = Pocket::new("dev-a");
    a.play(b"X", NOW);
    a.sync(&romm);
    a.play(b"Y", NOW + 10);
    romm.offline.store(true, Ordering::Relaxed);
    a.sync(&romm);
    assert_eq!(Book::load(&a.data).waiting(), vec![ROM]);
    a.play(b"X", NOW + 20); // restored from Older saves
    romm.offline.store(false, Ordering::Relaxed);
    assert_eq!(a.sync(&romm), Outcome::Same);
    assert!(Book::load(&a.data).waiting().is_empty());
}

#[test]
fn android_backups_never_keep_the_same_bytes_twice_a_day() {
    let d = tempfile::tempdir().unwrap();
    let p = BackupPlace { sram_path: d.path().join("saves/k/Game.srm"), backups: d.path().join("b"), states: None };
    p.keep(b"same").unwrap();
    p.keep(b"same").unwrap();
    p.keep(b"other").unwrap();
    let n = std::fs::read_dir(std::fs::read_dir(d.path().join("b/romm")).unwrap().next().unwrap().unwrap().path()).unwrap().count();
    assert_eq!(n, 2);
}

#[test]
fn clock_skew_on_send_never_rolls_back_new_play_when_romm_is_unchanged() {
    // Pocket B's clock is ahead of Pocket A's: A fetches B's save, plays on, and saves with a local timestamp earlier
    // than RomM's timestamp. Because RomM has not changed since they agreed (Step::Send), A's new play goes up and is
    // never rolled back; RomM's copy is still kept in backups. Only when both sides changed (Step::Apart) does the
    // clock decide.
    let romm = Romm::default();
    let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
    b.play(b"B progress", NOW + 3600);
    assert_eq!(b.sync(&romm), Outcome::Sent);
    assert!(matches!(a.sync(&romm), Outcome::Fetched { .. }));
    // A plays on while its own clock is 5 seconds (or 1 hour) behind B's clock.
    a.play(b"A new play 5s behind", NOW + 3595);
    assert_eq!(a.sync(&romm), Outcome::Sent, "small clock skew on Step::Send must upload, never roll back");
    assert_eq!(a.save().as_deref(), Some(&b"A new play 5s behind"[..]));
    assert_eq!(romm.newest(ROM).unwrap().bytes, b"A new play 5s behind");
    assert!(a.kept().contains(&b"B progress".to_vec()), "agreed version still kept in backups before upload");

    a.play(b"A new play 1h behind", NOW);
    assert_eq!(a.sync(&romm), Outcome::Sent, "larger clock skew on Step::Send still uploads when RomM is unchanged");
    assert_eq!(a.save().as_deref(), Some(&b"A new play 1h behind"[..]));
    assert_eq!(romm.newest(ROM).unwrap().bytes, b"A new play 1h behind");

    // When both sides changed since the agreement (Step::Apart), timestamps still decide.
    b.play(b"B newer play", NOW + 7200);
    assert!(matches!(b.sync(&romm), Outcome::KeptOurs));
    a.play(b"A older offline play", NOW + 4000);
    assert!(matches!(a.sync(&romm), Outcome::KeptTheirs { .. }), "both sides changed: RomM's newer save wins");
    assert_eq!(a.save().as_deref(), Some(&b"B newer play"[..]));
    assert!(a.kept().contains(&b"A older offline play".to_vec()));
}

#[test]
fn trailing_letters_make_no_time() {
    assert_eq!(parse_time("2026-03-02-extraT12:00:30Z"), None);
    assert_eq!(parse_time("2026-03-02T12:00:30:garbageZ"), None);
}

#[test]
fn a_save_from_romm_carries_when_it_was_played() {
    let romm = Romm::default();
    let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
    a.play(b"played at 9", NOW);
    a.sync(&romm);
    b.sync(&romm);
    let t = std::fs::metadata(&b.place.sram_path).unwrap().modified().unwrap();
    assert_eq!(t, std::time::UNIX_EPOCH + std::time::Duration::from_secs(NOW), "not the download's time");
}

#[test]
fn a_zone_that_is_not_one_is_no_time() {
    assert_eq!(parse_time("2026-03-02T12:00:30Z01"), None);
}

#[test]
fn a_zone_with_two_colons_is_no_time() {
    assert_eq!(parse_time("2026-03-02T12:00:30+01::00"), None);
    assert!(parse_time("2026-03-02T12:00:30+01:00").is_some());
}

#[test]
fn odd_null_fields_never_hide_a_good_save() {
    struct Nulls<'a>(&'a Romm);
    impl Net for Nulls<'_> {
        fn call(&self, m: &str, u: &str, t: Option<&str>, j: Option<&str>) -> Answer {
            let mut a = self.0.call(m, u, t, j);
            if m == "GET" && u.contains("/api/saves?") {
                let mut v: Vec<serde_json::Value> = serde_json::from_slice(&a.body).unwrap();
                for r in &mut v {
                    r["labels"] = serde_json::Value::Null;
                    r["missing_from_fs"] = serde_json::Value::Null;
                }
                v.push(serde_json::json!({"id": 5, "slot": "autosave", "updated_at": null, "labels": null, "file_size_bytes": 3, "content_hash": null}));
                a.body = serde_json::to_vec(&v).unwrap();
            }
            a
        }
        fn fetch(&self, u: &str, t: &str, p: &Path, s: u64, st: &AtomicBool, pr: &(dyn Fn(u64) + Sync)) -> Fetched {
            self.0.fetch(u, t, p, s, st, pr)
        }
    }
    let romm = Romm::default();
    romm.add(ROM, b"good", Some("dev-b"));
    let net = Nulls(&romm);
    let s = newest(&net, "http://romm", "tok", ROM).unwrap().unwrap();
    assert_eq!(s.md5.as_deref(), Some(crate::md5::hex(b"good").as_str()));
}

#[test]
fn a_blank_first_save_is_no_save() {
    // A core wrote the cartridge's blank memory at a first start offline: it never goes over a real save.
    let romm = Romm::default();
    let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
    a.play(b"real progress", NOW);
    a.sync(&romm);
    b.play(&[0xffu8; 64], NOW + 3600);
    assert!(matches!(b.sync(&romm), Outcome::Fetched { .. }));
    assert_eq!(b.save().as_deref(), Some(&b"real progress"[..]));
    assert_eq!(romm.newest(ROM).unwrap().bytes, b"real progress");
}

#[test]
fn a_zone_ending_in_a_colon_is_no_time() {
    assert_eq!(parse_time("2026-03-02T12:00:30+01:"), None);
}

#[test]
fn a_waiting_first_save_removed_since_waits_no_more() {
    let romm = Romm::default();
    let a = Pocket::new("dev-a");
    a.play(b"first", NOW);
    romm.offline.store(true, Ordering::Relaxed);
    a.sync(&romm);
    assert_eq!(Book::load(&a.data).waiting(), vec![ROM]);
    std::fs::remove_file(&a.place.sram_path).unwrap();
    romm.offline.store(false, Ordering::Relaxed);
    assert_eq!(a.sync(&romm), Outcome::Same);
    assert!(Book::load(&a.data).to_retry().is_empty());
}

#[test]
fn a_pockets_first_meeting_with_a_game_takes_romms_save_and_keeps_its_own() {
    // An empty memory card a core wrote at a first start offline (not all one byte) never goes over real progress.
    let romm = Romm::default();
    let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
    a.play(b"real progress", NOW);
    a.sync(&romm);
    b.play(b"MC\x00\x00 formatted empty card", NOW + 3600);
    assert!(matches!(b.sync(&romm), Outcome::KeptTheirs { .. }));
    assert_eq!(b.save().as_deref(), Some(&b"real progress"[..]));
    assert!(b.kept().contains(&b"MC\x00\x00 formatted empty card".to_vec()));
    assert_eq!(romm.newest(ROM).unwrap().bytes, b"real progress");
}

#[test]
fn a_power_cut_while_romms_save_went_in_is_still_said_next_time() {
    // The install finished (the history's journal at the next start), the sync never said so: the next one does.
    let romm = Romm::default();
    let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
    a.play(b"server save", NOW);
    a.sync(&romm);
    b.play(b"older local", NOW - 100);
    let md5 = crate::md5::hex(b"server save");
    std::fs::create_dir_all(b.data.join("romm")).unwrap();
    let mut book = Book::default();
    book.games.insert(ROM, Base { installing: Some((md5, true)), ..Base::default() });
    book.save(&b.data).unwrap();
    b.play(b"server save", NOW); // what the journal put in place
    assert_eq!(b.sync(&romm), Outcome::KeptTheirs { from: None });
    assert_eq!(b.sync(&romm), Outcome::Same, "said once");
}

#[test]
fn a_game_that_started_keeps_its_mark_until_its_sync_after_ran() {
    let d = tempfile::tempdir().unwrap();
    mark_played(d.path(), 7);
    mark_played(d.path(), 9);
    assert_eq!({ let mut v = played_marks(d.path()); v.sort(); v }, vec![7, 9]);
    clear_played(d.path(), 7);
    assert_eq!(played_marks(d.path()), vec![9], "powered off from game 9: it syncs at the next chance");
}

/// Manual single-game save sync from a game's card syncs only that one game and reports calm outcomes
/// ("Synced: save sent to RomM", "Up to date", "Synced: save from RomM", and clear offline error).
#[test]
fn single_game_manual_sync_updates_only_that_game_and_reports_calm_outcome() {
    use crate::romm_page::manual_sync_line;
    use crate::romm_states::Up;

    let romm = Romm::default();
    let a = Pocket::new("dev-a");
    let b = Pocket::new("dev-b");
    let other_rom = ROM + 1;

    // Pocket A has saves for ROM and OTHER_ROM; syncing ROM must only touch ROM.
    a.play(b"game1-progress", NOW);
    let other_place = BackupPlace {
        sram_path: a._dir.path().join("roms/gba/Other.srm"),
        backups: a._dir.path().join("backups"),
        states: None,
    };
    std::fs::write(&other_place.sram_path, b"other-game-untouched").unwrap();

    let o1 = a.sync(&romm);
    assert_eq!(o1, Outcome::Sent);
    assert_eq!(manual_sync_line(&o1, &Up::Nothing, None, true), ("Synced: save sent to RomM".into(), false));
    assert!(romm.newest(ROM).is_some(), "target game synced");
    assert!(romm.newest(other_rom).is_none(), "other game was not synced");

    // Second manual sync with no changes reports Up to date.
    let o2 = a.sync(&romm);
    assert_eq!(o2, Outcome::Same);
    assert_eq!(manual_sync_line(&o2, &Up::Nothing, None, true), ("Up to date".into(), false));

    // Pocket B pulls ROM's save cleanly via single-game sync.
    let o3 = b.sync(&romm);
    assert!(matches!(o3, Outcome::Fetched { .. }));
    assert_eq!(manual_sync_line(&o3, &Up::Nothing, None, true), ("Synced: save from RomM".into(), false));
    assert_eq!(b.save().as_deref(), Some(&b"game1-progress"[..]));

    // Offline single-game sync reports clear unreachable error and keeps local save intact.
    b.play(b"offline-progress", NOW + 120);
    romm.offline.store(true, Ordering::Relaxed);
    let o4 = b.sync(&romm);
    let (line, is_err) = manual_sync_line(&o4, &Up::Nothing, None, true);
    assert!(is_err);
    assert_eq!(line, Failure::Unreachable.words());
    assert_eq!(b.save().as_deref(), Some(&b"offline-progress"[..]));
}

/// Builds a minimal ZIP archive from `(name, method, raw_payload, declared_size, crc)` entries for testing.
fn make_zip(entries: &[(&str, u16, &[u8], u32, u32)]) -> Vec<u8> {
    let (mut out, mut central) = (Vec::new(), Vec::new());
    for &(name, method, payload, usize_decl, crc) in entries {
        let off = out.len() as u32;
        out.extend_from_slice(b"PK\x03\x04\x14\0\0\0");
        out.extend_from_slice(&method.to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&crc.to_le_bytes());
        out.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        out.extend_from_slice(&usize_decl.to_le_bytes());
        out.extend_from_slice(&(name.len() as u16).to_le_bytes());
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(name.as_bytes());
        out.extend_from_slice(payload);

        central.extend_from_slice(b"PK\x01\x02\x14\0\x14\0\0\0");
        central.extend_from_slice(&method.to_le_bytes());
        central.extend_from_slice(&[0; 4]);
        central.extend_from_slice(&crc.to_le_bytes());
        central.extend_from_slice(&(payload.len() as u32).to_le_bytes());
        central.extend_from_slice(&usize_decl.to_le_bytes());
        central.extend_from_slice(&(name.len() as u16).to_le_bytes());
        central.extend_from_slice(&[0; 12]);
        central.extend_from_slice(&off.to_le_bytes());
        central.extend_from_slice(name.as_bytes());
    }
    let cd_off = out.len() as u32;
    let cd_len = central.len() as u32;
    out.extend_from_slice(&central);
    out.extend_from_slice(b"PK\x05\x06\0\0\0\0");
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&(entries.len() as u16).to_le_bytes());
    out.extend_from_slice(&cd_len.to_le_bytes());
    out.extend_from_slice(&cd_off.to_le_bytes());
    out.extend_from_slice(&[0, 0]);
    out
}

fn deflated_zip(files: &[(&str, &[u8])]) -> Vec<u8> {
    let owned: Vec<(&str, Vec<u8>, u32, u32)> = files
        .iter()
        .map(|&(name, data)| (name, miniz_oxide::deflate::compress_to_vec(data, 6), data.len() as u32, crc32fast::hash(data)))
        .collect();
    let specs: Vec<(&str, u16, &[u8], u32, u32)> = owned.iter().map(|(n, c, l, crc)| (*n, 8, c.as_slice(), *l, *crc)).collect();
    make_zip(&specs)
}

#[test]
fn zipped_rom_already_on_card_matches_inner_md5_and_updates_book_on_mtime_change() {
    let d = tempfile::tempdir().unwrap();
    let data = d.path().join("data");
    // Larger than STREAM_BUF (64 KiB) with mixed compressible and pseudo-random bytes so streaming crosses multiple chunks.
    let rom: Vec<u8> = (0..200_000u32).map(|i| if i % 5 == 0 { 0 } else { (i.wrapping_mul(2654435761) >> 24) as u8 }).collect();
    let inner_md5 = crate::md5::hex(&rom);
    let zip_bytes = deflated_zip(&[("readme.txt", b"info"), ("Super Demo (USA).sfc", &rom)]);
    let zip_path = d.path().join("snes/Super Demo (USA).zip");
    std::fs::create_dir_all(zip_path.parent().unwrap()).unwrap();
    std::fs::write(&zip_path, &zip_bytes).unwrap();
    assert_ne!(crate::md5::hex(&zip_bytes), inner_md5, "outer zip MD5 differs from inner ROM MD5");

    // Pre-existing zip on the card (never downloaded by pocket-ui): RomM reports fs_size_bytes = zip size and inner ROM MD5.
    let files = vec![GameFile { path: zip_path.clone(), size: Some(zip_bytes.len() as u64), md5: Some(inner_md5.clone()) }];
    assert!(is_romms_file(&data, 42, &files, &["sfc", "smc"]), "deflated zipped ROM matches RomM's inner MD5");
    let first_sig = Book::load(&data).files.get(&42).cloned().expect("remembered in book after matching");

    // Pure mtime change (e.g. copied from backup): re-checked via inner MD5 and refreshed in the book.
    let f = std::fs::File::options().write(true).open(&zip_path).unwrap();
    f.set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(NOW + 500)).unwrap();
    assert!(is_romms_file(&data, 42, &files, &["sfc", "smc"]), "re-verified after mtime change");
    let second_sig = Book::load(&data).files.get(&42).cloned().expect("book refreshed");
    assert_ne!(first_sig, second_sig, "new mtime stored in book so later starts hit the fast path");

    // Stored (method 0) zip with a different compression ratio / zip size still matches the exact inner ROM MD5.
    let stored_zip = crate::archive::tests::zip_of(&[("Super Demo (USA).sfc", &rom)]);
    assert_ne!(stored_zip.len(), zip_bytes.len());
    std::fs::write(&zip_path, &stored_zip).unwrap();
    let files_different_zip_size = vec![GameFile { path: zip_path.clone(), size: Some(zip_bytes.len() as u64), md5: Some(inner_md5) }];
    assert!(is_romms_file(&data, 43, &files_different_zip_size, &["sfc", "smc"]), "same inner ROM repacked at another compression level still matches");

    // A .7z ROM already on the card matches RomM's inner ROM MD5 too.
    let sevenz_src = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/7z/game.7z");
    let sevenz_path = d.path().join("gba/Pocket Demo.7z");
    std::fs::create_dir_all(sevenz_path.parent().unwrap()).unwrap();
    std::fs::copy(&sevenz_src, &sevenz_path).unwrap();
    let sevenz_len = std::fs::metadata(&sevenz_path).unwrap().len();
    let sevenz_rom: Vec<u8> = (0..4096u32).map(|i| ((i * 31 + i / 7) & 255) as u8).collect();
    let sevenz_files = vec![GameFile { path: sevenz_path, size: Some(sevenz_len), md5: Some(crate::md5::hex(&sevenz_rom)) }];
    assert!(is_romms_file(&data, 44, &sevenz_files, &["gba"]), ".7z ROM matches RomM's inner MD5");
}

#[test]
fn zipped_rom_hack_with_same_name_and_size_is_refused() {
    let d = tempfile::tempdir().unwrap();
    let data = d.path().join("data");
    let stock_rom = b"SNES-STOCK-ROM-BYTES-1234567890";
    let hacked_rom = b"SNES-HACKD-ROM-BYTES-1234567890";
    assert_eq!(stock_rom.len(), hacked_rom.len());
    let stock_zip = crate::archive::tests::zip_of(&[("Game.sfc", stock_rom)]);
    let hacked_zip = crate::archive::tests::zip_of(&[("Game.sfc", hacked_rom)]);
    assert_eq!(stock_zip.len(), hacked_zip.len(), "exact same zip length as stock");

    let zip_path = d.path().join("snes/Game.zip");
    std::fs::create_dir_all(zip_path.parent().unwrap()).unwrap();
    std::fs::write(&zip_path, &hacked_zip).unwrap();

    let files = vec![GameFile { path: zip_path, size: Some(stock_zip.len() as u64), md5: Some(crate::md5::hex(stock_rom)) }];
    assert!(!is_romms_file(&data, 50, &files, &["sfc", "smc"]), "patched ROM inside zip must never share RomM's save");
    assert!(!Book::load(&data).files.contains_key(&50), "rejected zip is never recorded in the book");
}

#[test]
fn zip_bomb_entries_over_limit_are_rejected_safely() {
    let d = tempfile::tempdir().unwrap();
    let data = d.path().join("data");

    // 1. Central directory declares an uncompressed entry larger than HASH_MAX (1 GiB + 1): skipped without inflating.
    let small_payload = miniz_oxide::deflate::compress_to_vec(b"tiny", 6);
    let declared_huge = make_zip(&[("Bomb.gba", 8, &small_payload, (HASH_MAX as u32) + 1, crc32fast::hash(b"tiny"))]);
    let huge_path = d.path().join("gba/HugeDeclared.zip");
    std::fs::create_dir_all(huge_path.parent().unwrap()).unwrap();
    std::fs::write(&huge_path, &declared_huge).unwrap();
    let files = vec![GameFile { path: huge_path, size: Some(declared_huge.len() as u64), md5: Some(crate::md5::hex(b"tiny")) }];
    assert!(!is_romms_file(&data, 60, &files, &["gba"]), "entry declaring > HASH_MAX is rejected");

    // 2. Dishonest zip bomb: central directory claims 64 bytes while the deflate stream actually expands to 4 MiB of zeros.
    let four_mb = vec![0u8; 4 << 20];
    let compressed_zeros = miniz_oxide::deflate::compress_to_vec(&four_mb, 9);
    let dishonest = make_zip(&[("Bomb.gba", 8, &compressed_zeros, 64, crc32fast::hash(&four_mb))]);
    let bomb_path = d.path().join("gba/DishonestBomb.zip");
    std::fs::write(&bomb_path, &dishonest).unwrap();
    let bomb_files = vec![GameFile { path: bomb_path.clone(), size: Some(dishonest.len() as u64), md5: Some(crate::md5::hex(&four_mb)) }];
    assert!(!is_romms_file(&data, 61, &bomb_files, &["gba"]), "deflate stream expanding past its declared size is aborted");

    // 3. Direct streaming cap check: an honest 4 MiB entry is rejected when max_bytes is smaller than its size.
    let honest_big = deflated_zip(&[("FourMB.gba", &four_mb)]);
    let honest_path = d.path().join("gba/FourMB.zip");
    std::fs::write(&honest_path, &honest_big).unwrap();
    let want = crate::md5::hex(&four_mb);
    assert!(
        !crate::archive::selected_entry_matches(
            &honest_path,
            &["gba"],
            1 << 20,
            crate::md5::Md5::default,
            |m, c| m.update(c),
            |m| m.finish_hex() == want,
        ),
        "entries larger than max_bytes are rejected before streaming"
    );
}

#[test]
fn md5_comparison_is_case_insensitive_for_loose_and_zipped_roms() {
    let d = tempfile::tempdir().unwrap();
    let data = d.path().join("data");

    // Loose ROM with uppercase MD5 from server.
    let loose_bytes = b"case test gba rom";
    let loose_path = d.path().join("gba/Case.gba");
    std::fs::create_dir_all(loose_path.parent().unwrap()).unwrap();
    std::fs::write(&loose_path, loose_bytes).unwrap();
    let upper = crate::md5::hex(loose_bytes).to_ascii_uppercase();
    assert!(upper.chars().any(|c| c.is_ascii_uppercase()), "digest contains hex letters: {upper}");
    let loose_files = vec![GameFile { path: loose_path, size: Some(loose_bytes.len() as u64), md5: Some(upper.clone()) }];
    assert!(is_romms_file(&data, 70, &loose_files, &["gba"]), "loose ROM matches uppercase MD5");

    // Zipped ROM with uppercase inner MD5 from server.
    let zip_bytes = deflated_zip(&[("Case.gba", loose_bytes)]);
    let zip_path = d.path().join("gba/Case.zip");
    std::fs::write(&zip_path, &zip_bytes).unwrap();
    let zip_files = vec![GameFile { path: zip_path, size: Some(zip_bytes.len() as u64), md5: Some(upper) }];
    assert!(is_romms_file(&data, 71, &zip_files, &["gba"]), "zipped ROM matches uppercase inner MD5");
}

#[test]
fn multi_file_archive_matches_only_selected_entry_and_invalidates_unversioned_cache() {
    let d = tempfile::tempdir().unwrap();
    let data = d.path().join("data");

    let rom_a_hack = b"SNES-HACKED-SELECTED-ROM";
    let rom_b_stock = b"SNES-STOCK-UNSELECTED-ROM";
    let stock_md5 = crate::md5::hex(rom_b_stock);

    // 1. Multi-file ZIP where core selects Game.sfc (different hash) while Bonus.bin holds RomM's MD5.
    let zip_bytes = deflated_zip(&[("Game.sfc", rom_a_hack), ("Bonus.bin", rom_b_stock)]);
    let zip_path = d.path().join("snes/Multi.zip");
    std::fs::create_dir_all(zip_path.parent().unwrap()).unwrap();
    std::fs::write(&zip_path, &zip_bytes).unwrap();
    assert_eq!(crate::archive::extract_rom(&zip_path, &["sfc", "smc"]).unwrap().0, "Game.sfc");
    let files = vec![GameFile { path: zip_path.clone(), size: Some(zip_bytes.len() as u64), md5: Some(stock_md5.clone()) }];
    assert!(
        !is_romms_file(&data, 80, &files, &["sfc", "smc"]),
        "sync must never match an unselected entry inside a multi-file zip",
    );

    // 2. Old unversioned cache entry (pre-v2 format) must NOT bypass re-verification.
    let legacy_sig = identity_base(&files).unwrap();
    update_book(&data, |b| {
        b.files.insert(80, legacy_sig);
    });
    assert!(
        !is_romms_file(&data, 80, &files, &["sfc", "smc"]),
        "legacy unversioned Book::files entry must be ignored and re-checked",
    );

    // 3. Multi-file ZIP with two candidate ROMs of the same extension is refused by launch and sync alike.
    let two_roms_zip = deflated_zip(&[("A.sfc", rom_a_hack), ("B.sfc", rom_b_stock)]);
    let two_path = d.path().join("snes/Two.zip");
    std::fs::write(&two_path, &two_roms_zip).unwrap();
    assert!(crate::archive::extract_rom(&two_path, &["sfc", "smc"]).is_err());
    let two_files = vec![GameFile { path: two_path, size: Some(two_roms_zip.len() as u64), md5: Some(stock_md5.clone()) }];
    assert!(!is_romms_file(&data, 81, &two_files, &["sfc", "smc"]));

    // 4. Multi-file ZIP where readme.txt holds RomM's MD5 while Game.sfc does not.
    let readme_zip = deflated_zip(&[("Game.sfc", rom_a_hack), ("readme.txt", rom_b_stock)]);
    let readme_path = d.path().join("snes/ReadmeMatch.zip");
    std::fs::write(&readme_path, &readme_zip).unwrap();
    let readme_files = vec![GameFile { path: readme_path, size: Some(readme_zip.len() as u64), md5: Some(stock_md5.clone()) }];
    assert!(!is_romms_file(&data, 82, &readme_files, &["sfc", "smc"]));

    // 5. Multi-file 7z where core selects Hack.gba (wrong hash) while Stock.bin holds RomM's MD5.
    let sevenz_multi = crate::seven_zip::tests::copy_7z(&[("Hack.gba", rom_a_hack), ("Stock.bin", rom_b_stock)], true);
    let sevenz_multi_path = d.path().join("gba/Multi.7z");
    std::fs::create_dir_all(sevenz_multi_path.parent().unwrap()).unwrap();
    std::fs::write(&sevenz_multi_path, &sevenz_multi).unwrap();
    assert_eq!(crate::archive::extract_rom(&sevenz_multi_path, &["gba"]).unwrap().0, "Hack.gba");
    let sevenz_multi_files = vec![GameFile { path: sevenz_multi_path, size: Some(sevenz_multi.len() as u64), md5: Some(stock_md5) }];
    assert!(
        !is_romms_file(&data, 83, &sevenz_multi_files, &["gba"]),
        "sync must never match an unselected entry inside a multi-file 7z",
    );

    // 6. Real 7z fixtures: matching About.txt in game.7z or either ROM in two.7z must both return false.
    let about_md5 = crate::md5::hex(b"Pocket Demo\nA test file, no game.\n");
    let game7z = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/7z/game.7z");
    let game7z_len = std::fs::metadata(&game7z).unwrap().len();
    assert!(!is_romms_file(
        &data,
        84,
        &[GameFile { path: game7z, size: Some(game7z_len), md5: Some(about_md5) }],
        &["gba"],
    ));
    let two7z = Path::new(env!("CARGO_MANIFEST_DIR")).join("testdata/7z/two.7z");
    let two7z_len = std::fs::metadata(&two7z).unwrap().len();
    let fixture_rom: Vec<u8> = (0..4096u32).map(|i| ((i * 31 + i / 7) & 255) as u8).collect();
    assert!(!is_romms_file(
        &data,
        85,
        &[GameFile { path: two7z, size: Some(two7z_len), md5: Some(crate::md5::hex(&fixture_rom)) }],
        &["gba"],
    ));
}

#[test]
fn empty_or_missing_top_save_never_forces_overwrite_on_409() {
    // A 0-byte or missing_from_fs ghost row on top of the slot must never trigger an automatic overwrite=true upload:
    // both resend and apart paths treat HTTP 409 as a conflict and leave the slot and local save intact.
    struct ForbidOverwrite<'a>(&'a Romm);
    impl Net for ForbidOverwrite<'_> {
        fn call(&self, m: &str, u: &str, t: Option<&str>, j: Option<&str>) -> Answer {
            self.0.call(m, u, t, j)
        }
        fn fetch(&self, u: &str, t: &str, p: &Path, s: u64, st: &AtomicBool, pr: &(dyn Fn(u64) + Sync)) -> Fetched {
            self.0.fetch(u, t, p, s, st, pr)
        }
        fn upload(&self, u: &str, t: &str, f: &str, n: &str, file: &Path) -> Answer {
            assert_eq!(query(u, "overwrite"), Some("false"), "automatic sync must never send overwrite=true: {u}");
            self.0.upload(u, t, f, n, file)
        }
    }

    let romm = Romm::default();
    let a = Pocket::new("dev-a");
    a.play(b"v1", NOW);
    assert_eq!(a.sync(&romm), Outcome::Sent);

    // Another client uploads a 0-byte row on top of v1; RomM's slot head is now that empty row.
    romm.add(ROM, b"", Some("dev-b"));
    a.play(b"v2", NOW + 100);
    let net = ForbidOverwrite(&romm);
    let open = Gate::default();
    let ctx = Ctx { net: &net, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &a.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx, ROM, &a.place), Outcome::Waiting(Failure::Server(409)));
    assert_eq!(a.save().as_deref(), Some(&b"v2"[..]));
    assert_eq!(Book::load(&a.data).waiting(), vec![ROM]);

    // Same on Step::Apart (KeptOurs) with a missing_from_fs ghost row on top of a valid save.
    struct MissingTop<'a> {
        romm: &'a Romm,
        ghost_id: u64,
    }
    impl Net for MissingTop<'_> {
        fn call(&self, m: &str, u: &str, t: Option<&str>, j: Option<&str>) -> Answer {
            let mut a = self.romm.call(m, u, t, j);
            if m == "GET" && u.contains("/api/saves?") {
                let mut rows: Vec<serde_json::Value> = serde_json::from_slice(&a.body).unwrap();
                rows.push(serde_json::json!({
                    "id": self.ghost_id, "rom_id": ROM, "file_name": "ghost.srm", "file_size_bytes": 128,
                    "updated_at": iso(NOW + 900_000), "content_hash": crate::md5::hex(b"ghost"), "slot": "autosave",
                    "origin_device_id": "dev-b", "missing_from_fs": true, "labels": [],
                }));
                a.body = serde_json::to_vec(&rows).unwrap();
            }
            a
        }
        fn fetch(&self, u: &str, t: &str, p: &Path, s: u64, st: &AtomicBool, pr: &(dyn Fn(u64) + Sync)) -> Fetched {
            self.romm.fetch(u, t, p, s, st, pr)
        }
        fn upload(&self, u: &str, _t: &str, _f: &str, _n: &str, _file: &Path) -> Answer {
            assert_eq!(query(u, "overwrite"), Some("false"), "apart path must never send overwrite=true: {u}");
            Answer { status: 409, body: br#"{"detail":"Slot has a newer save since your last sync"}"#.to_vec() }
        }
    }
    romm.add(ROM, b"v3_from_b", Some("dev-b"));
    a.play(b"v4_newer_a", NOW + 50_000);
    let missing_net = MissingTop { romm: &romm, ghost_id: 500 };
    let ctx_apart = Ctx { net: &missing_net, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &a.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx_apart, ROM, &a.place), Outcome::Waiting(Failure::Server(409)));
    assert_eq!(romm.newest(ROM).unwrap().bytes, b"v3_from_b");
}

#[test]
fn toctou_upload_between_slot_check_and_post_never_overwrites_concurrent_save() {
    // Models a RomM server with 1-version slot retention: an overwrite=true POST evicts any valid save uploaded
    // by Device B right between A's last GET /api/saves slot check and A's POST /api/saves.
    // Verifies across resend, apart (KeptOurs), and empty-ghost-only paths that A never sends overwrite=true
    // and Device B's concurrent save remains 100% intact.
    struct OneVersionToctou<'a> {
        romm: &'a Romm,
        inject_after_get: AtomicU64,
        gets: AtomicU64,
        injected_bytes: &'static [u8],
        injected: AtomicBool,
        ghost_id: Option<u64>,
    }
    impl Net for OneVersionToctou<'_> {
        fn call(&self, m: &str, u: &str, t: Option<&str>, j: Option<&str>) -> Answer {
            let mut a = self.romm.call(m, u, t, j);
            if m == "GET" && u.contains("/api/saves?") {
                if let Some(gid) = self.ghost_id {
                    let mut rows: Vec<serde_json::Value> = serde_json::from_slice(&a.body).unwrap();
                    rows.push(serde_json::json!({
                        "id": gid, "rom_id": ROM, "file_name": "ghost.srm", "file_size_bytes": 64,
                        "updated_at": iso(NOW + 900_000), "content_hash": crate::md5::hex(b"ghost"), "slot": "autosave",
                        "origin_device_id": "dev-b", "missing_from_fs": true, "labels": [],
                    }));
                    a.body = serde_json::to_vec(&rows).unwrap();
                }
                let n = self.gets.fetch_add(1, Ordering::Relaxed) + 1;
                if n == self.inject_after_get.load(Ordering::Relaxed) && !self.injected.swap(true, Ordering::Relaxed) {
                    // Device B uploads a real save right after A's slot-check GET and before A's POST.
                    let mut versions = self.romm.versions.lock().unwrap();
                    versions.retain(|v| v.rom != ROM);
                    drop(versions);
                    self.romm.add(ROM, self.injected_bytes, Some("dev-b"));
                }
            }
            a
        }
        fn fetch(&self, u: &str, t: &str, p: &Path, s: u64, st: &AtomicBool, pr: &(dyn Fn(u64) + Sync)) -> Fetched {
            self.romm.fetch(u, t, p, s, st, pr)
        }
        fn upload(&self, u: &str, t: &str, f: &str, n: &str, file: &Path) -> Answer {
            assert_ne!(query(u, "overwrite"), Some("true"), "must never send overwrite=true: {u}");
            // Simulate 1-version retention on accepted uploads (and 409 on overwrite=false when behind or blocked by ghost).
            if self.ghost_id.is_some() && query(u, "overwrite") != Some("true") {
                return Answer { status: 409, body: br#"{"detail":"Slot has a newer save since your last sync"}"#.to_vec() };
            }
            let ans = self.romm.upload(u, t, f, n, file);
            if (200..300).contains(&ans.status) {
                let mut versions = self.romm.versions.lock().unwrap();
                if let Some(last) = versions.iter().filter(|v| v.rom == ROM).max_by_key(|v| (v.updated, v.id)).cloned() {
                    versions.retain(|v| v.rom != ROM || v.id == last.id);
                }
            }
            ans
        }
    }

    let open = Gate::default();

    // 1. resend + ghost path: GET #1 (initial newest) -> POST #1 (409) -> GET #2 (newest_in_slot) ->
    //    fetch(v1) -> POST #2 (409) -> GET #3 (slot check where old code sent overwrite=true after!).
    let romm1 = Romm::default();
    let a1 = Pocket::new("dev-a");
    a1.play(b"v1", NOW);
    assert_eq!(a1.sync(&romm1), Outcome::Sent);
    romm1.add(ROM, b"", Some("dev-b"));
    a1.play(b"v2_from_a", NOW + 100);
    let net1 = OneVersionToctou {
        romm: &romm1,
        inject_after_get: AtomicU64::new(3),
        gets: AtomicU64::new(0),
        injected_bytes: b"B_concurrent_save_resend",
        injected: AtomicBool::new(false),
        ghost_id: None,
    };
    let ctx1 = Ctx { net: &net1, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &a1.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx1, ROM, &a1.place), Outcome::Waiting(Failure::Server(409)));
    assert!(net1.injected.load(Ordering::Relaxed), "B's save was injected right after the final GET");
    assert_eq!(romm1.newest(ROM).unwrap().bytes, b"B_concurrent_save_resend", "B's concurrent save stays untouched");

    // 2. apart (KeptOurs) + missing_from_fs ghost path: GET #1 (initial) -> fetch(v2) -> POST #1 (409) ->
    //    GET #2 (slot check where old code sent overwrite=true after!).
    let romm2 = Romm::default();
    let a2 = Pocket::new("dev-a");
    a2.play(b"v1", NOW);
    assert_eq!(a2.sync(&romm2), Outcome::Sent);
    romm2.add(ROM, b"v2_from_b", Some("dev-b"));
    a2.play(b"v3_newer_a", NOW + 50_000);
    let net2 = OneVersionToctou {
        romm: &romm2,
        inject_after_get: AtomicU64::new(2),
        gets: AtomicU64::new(0),
        injected_bytes: b"B_concurrent_save_apart",
        injected: AtomicBool::new(false),
        ghost_id: Some(700),
    };
    let ctx2 = Ctx { net: &net2, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &a2.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx2, ROM, &a2.place), Outcome::Waiting(Failure::Server(409)));
    assert!(net2.injected.load(Ordering::Relaxed));
    assert_eq!(romm2.newest(ROM).unwrap().bytes, b"B_concurrent_save_apart", "B's concurrent save stays untouched on apart path");

    // 3. resend(None) ghost-only slot path: GET #1 (None) -> POST #1 (409) -> GET #2 (None, where old code sent overwrite=true!).
    let romm3 = Romm::default();
    romm3.add(ROM, b"", Some("dev-b"));
    let a3 = Pocket::new("dev-a");
    a3.play(b"a_first", NOW + 100);
    let net3 = OneVersionToctou {
        romm: &romm3,
        inject_after_get: AtomicU64::new(2),
        gets: AtomicU64::new(0),
        injected_bytes: b"B_concurrent_save_empty_slot",
        injected: AtomicBool::new(false),
        ghost_id: None,
    };
    let ctx3 = Ctx { net: &net3, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &a3.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx3, ROM, &a3.place), Outcome::Waiting(Failure::Server(409)));
    assert!(net3.injected.load(Ordering::Relaxed));
    assert_eq!(romm3.newest(ROM).unwrap().bytes, b"B_concurrent_save_empty_slot", "B's concurrent save stays untouched on ghost-only path");
}

#[test]
fn real_concurrent_save_behind_409_is_never_overwritten_even_with_empty_ghost() {
    // Safety guard for Bug #1: if another device uploads a real valid save between our download(s) and our send(false),
    // we must NOT pass overwrite=true even if a 0-byte ghost row is also present.
    struct RaceRealSave<'a> {
        romm: &'a Romm,
        fetches: AtomicU64,
    }
    impl Net for RaceRealSave<'_> {
        fn call(&self, m: &str, u: &str, t: Option<&str>, j: Option<&str>) -> Answer {
            self.romm.call(m, u, t, j)
        }
        fn fetch(&self, u: &str, t: &str, p: &Path, s: u64, st: &AtomicBool, pr: &(dyn Fn(u64) + Sync)) -> Fetched {
            let r = self.romm.fetch(u, t, p, s, st, pr);
            // 1st fetch is keep_theirs(v1); 2nd fetch is resend's download(v1). Inject a real concurrent save
            // right after resend downloads v1 so it has never been backed up or seen by this Pocket.
            if self.fetches.fetch_add(1, Ordering::Relaxed) == 1 {
                self.romm.add(ROM, b"v_race_real", Some("dev-b"));
                self.romm.add(ROM, b"", Some("dev-b"));
            }
            r
        }
        fn upload(&self, u: &str, t: &str, f: &str, n: &str, file: &Path) -> Answer {
            assert_ne!(query(u, "overwrite"), Some("true"), "must never overwrite a real concurrent save");
            self.romm.upload(u, t, f, n, file)
        }
    }
    let romm = Romm::default();
    let a = Pocket::new("dev-a");
    a.play(b"v1", NOW);
    assert_eq!(a.sync(&romm), Outcome::Sent);
    romm.add(ROM, b"", Some("dev-b")); // initial 0-byte triggers resend
    a.play(b"v2", NOW + 100);
    let net = RaceRealSave { romm: &romm, fetches: AtomicU64::new(0) };
    let open = Gate::default();
    let ctx = Ctx { net: &net, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &a.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx, ROM, &a.place), Outcome::Waiting(Failure::Server(409)));
    assert_eq!(
        newest(&romm, "http://romm", "tok", ROM).unwrap().unwrap().md5.as_deref(),
        Some(crate::md5::hex(b"v_race_real").as_str()),
        "real concurrent save stays untouched",
    );
}

#[test]
fn kept_aside_blocks_continue_upload_and_manual_sync_stays_honest() {
    use crate::romm_page::manual_sync_line;
    use crate::romm_states::{Up, NO_SAVE};

    let romm = Romm::default();
    let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
    a.play(b"v1", NOW);
    a.sync(&romm);
    b.sync(&romm);
    b.play(b"v2", NOW + 3600);
    b.sync(&romm);

    let later = now_secs() + 7200;
    let open = Gate::default();
    let ctx = Ctx { net: &romm, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &a.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    let place = WithContinue(&a.place, later);
    let v1_md5 = crate::md5::hex(b"v1");

    // 1st sync: KeptAside.
    assert_eq!(sync_game(&ctx, ROM, &place), Outcome::KeptAside);
    let book = Book::load(&a.data);
    assert!(book.has_aside(ROM));
    assert!(!book.save_on_romm(ROM, &v1_md5), "old v1 must not count as on_romm while v2 is kept aside");
    assert!(!book.save_on_romm(ROM, NO_SAVE), "NO_SAVE must not count as on_romm while RomM's save is kept aside");

    // 2nd sync: automatic sync returns Same (quiet), but manual Sync saves stays honest instead of saying "Up to date".
    let second = sync_game(&ctx, ROM, &place);
    assert_eq!(second, Outcome::Same, "automatic sync stays quiet");
    let reported = manual_outcome(second, &Book::load(&a.data), ROM);
    assert_eq!(reported, Outcome::KeptAside);
    assert_eq!(
        manual_sync_line(&reported, &Up::Nothing, None, true),
        ("Your Continue is newer. RomM's save is in Older saves.".into(), false),
    );
    assert_eq!(
        manual_sync_line(&reported, &Up::Nothing, None, false),
        ("Your Continue is newer. RomM's save is in the backup folder.".into(), false),
    );

    // Once A saves new in-game progress (v3) and syncs it, aside clears and manual Sync saves reports "Up to date".
    a.play(b"v3", later + 60);
    assert_eq!(a.sync(&romm), Outcome::KeptOurs);
    let book_after = Book::load(&a.data);
    assert!(!book_after.has_aside(ROM));
    assert!(book_after.save_on_romm(ROM, &crate::md5::hex(b"v3")));
    assert_eq!(manual_outcome(Outcome::Same, &book_after, ROM), Outcome::Same);
}

#[test]
fn deleted_device_404_reports_signed_out_on_upload_and_download() {
    use crate::romm_page::{manual_sync_line, saves_line, When};
    use crate::romm_states::Up;

    struct DeletedDevice<'a>(&'a Romm);
    impl Net for DeletedDevice<'_> {
        fn call(&self, m: &str, u: &str, t: Option<&str>, j: Option<&str>) -> Answer {
            if m == "GET" && u.ends_with("/api/devices/dev-deleted") {
                return Answer { status: 404, body: br#"{"detail":"Device with ID dev-deleted not found"}"#.to_vec() };
            }
            self.0.call(m, u, t, j)
        }
        fn fetch(&self, u: &str, _t: &str, _p: &Path, _s: u64, _st: &AtomicBool, _pr: &(dyn Fn(u64) + Sync)) -> Fetched {
            if query(u, "device_id") == Some("dev-deleted") {
                return Fetched::Status(404);
            }
            Fetched::Status(404)
        }
        fn upload(&self, u: &str, _t: &str, _f: &str, _n: &str, _file: &Path) -> Answer {
            if query(u, "device_id") == Some("dev-deleted") {
                return Answer { status: 404, body: br#"{"detail":"Device with ID dev-deleted not found"}"#.to_vec() };
            }
            Answer { status: 404, body: br#"{"detail":"Rom 7 not found"}"#.to_vec() }
        }
    }

    let romm = Romm::default();
    let net = DeletedDevice(&romm);
    let open = Gate::default();

    // Upload with a deleted device -> Waiting(SignedOut), never Gone ("missing game").
    let up_pocket = Pocket::new("dev-deleted");
    up_pocket.play(b"mine", NOW);
    let ctx_up = Ctx { net: &net, server: "http://romm", token: "tok", device_id: Some("dev-deleted"), data_dir: &up_pocket.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    let o_up = sync_game(&ctx_up, ROM, &up_pocket.place);
    assert_eq!(o_up, Outcome::Waiting(Failure::SignedOut));
    assert_eq!(manual_sync_line(&o_up, &Up::Nothing, None, true), (Failure::SignedOut.words(), true));
    assert_eq!(saves_line(&o_up, "Game", When::AfterGame, false, true, true).as_deref(), Some(Failure::SignedOut.words().as_str()));

    // Download with a deleted device -> NotFetched(SignedOut), prompting re-pair on both shelf and card.
    romm.add(ROM, b"from other", Some("dev-b"));
    let down_pocket = Pocket::new("dev-deleted");
    let ctx_down = Ctx { net: &net, server: "http://romm", token: "tok", device_id: Some("dev-deleted"), data_dir: &down_pocket.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    let o_down = sync_game(&ctx_down, ROM, &down_pocket.place);
    assert_eq!(o_down, Outcome::NotFetched(Failure::SignedOut));
    assert_eq!(manual_sync_line(&o_down, &Up::Nothing, None, true), (Failure::SignedOut.words(), true));
    assert_eq!(saves_line(&o_down, "Game", When::Start, false, false, true).as_deref(), Some(Failure::SignedOut.words().as_str()));

    // Control: a genuine missing-ROM 404 while the device still exists (GET /api/devices/dev-a -> 200) stays Failure::Gone.
    let romm_empty = Romm::default();
    let net_gone = DeletedDevice(&romm_empty);
    let ok_pocket = Pocket::new("dev-a");
    ok_pocket.play(b"mine", NOW);
    let ctx_gone = Ctx { net: &net_gone, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &ok_pocket.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx_gone, ROM, &ok_pocket.place), Outcome::Waiting(Failure::Gone));
}

#[test]
fn ordinary_404_with_device_in_text_never_triggers_signed_out() {
    struct Body404<'a> {
        romm: &'a Romm,
        body: &'static [u8],
    }
    impl Net for Body404<'_> {
        fn call(&self, m: &str, u: &str, t: Option<&str>, j: Option<&str>) -> Answer {
            self.romm.call(m, u, t, j)
        }
        fn fetch(&self, u: &str, t: &str, p: &Path, s: u64, st: &AtomicBool, pr: &(dyn Fn(u64) + Sync)) -> Fetched {
            self.romm.fetch(u, t, p, s, st, pr)
        }
        fn upload(&self, _u: &str, _t: &str, _f: &str, _n: &str, _file: &Path) -> Answer {
            Answer { status: 404, body: self.body.to_vec() }
        }
    }

    let romm = Romm::default();
    let open = Gate::default();

    // Every one of these 404 bodies mentions "device" (game title, path, another device id, raw text) while
    // GET /api/devices/dev-a still answers 200: none of them may falsely report SignedOut.
    for body in [
        &br#"{"detail":"Rom 'Device Manager (USA).gba' not found"}"#[..],
        &br#"{"detail":"File /roms/gba/my-device/game.gba not found"}"#[..],
        &br#"{"detail":"Device with ID other-dev not found"}"#[..],
        &b"404 Not Found: /api/roms/device-demo"[..],
    ] {
        let p = Pocket::new("dev-a");
        p.play(b"mine", NOW);
        let net = Body404 { romm: &romm, body };
        let ctx = Ctx { net: &net, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &p.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
        assert_eq!(
            sync_game(&ctx, ROM, &p.place),
            Outcome::Waiting(Failure::Gone),
            "404 with body {:?} must stay Failure::Gone when device exists",
            String::from_utf8_lossy(body),
        );
    }

    // Conversely, when GET /api/devices/{id} actually returns 404, even a generic 404 body maps to SignedOut.
    let gone_dev = Pocket::new("dev-deleted");
    gone_dev.play(b"mine", NOW);
    let net_del = Body404 { romm: &romm, body: br#"{"detail":"Not found"}"# };
    let ctx_del = Ctx { net: &net_del, server: "http://romm", token: "tok", device_id: Some("dev-deleted"), data_dir: &gone_dev.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx_del, ROM, &gone_dev.place), Outcome::Waiting(Failure::SignedOut));
}
