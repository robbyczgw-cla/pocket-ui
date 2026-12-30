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
    /// Requests about Continue states (`/api/states`, `romm_states`): this RomM keeps none.
    states: AtomicU64,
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
        if path.starts_with("/api/states") {
            self.states.fetch_add(1, Ordering::Relaxed);
            return Answer { status: 404, body: Vec::new() };
        }
        match (method, path) {
            ("PUT", p) if p.starts_with("/api/saves/") && p.ends_with("/labels") => {
                let id: u64 = p["/api/saves/".len()..p.len() - "/labels".len()].parse().unwrap();
                let v: serde_json::Value = serde_json::from_str(json.unwrap()).unwrap();
                let labels = v["labels"].as_array().unwrap().iter().map(|l| l.as_str().unwrap().to_string()).collect();
                self.versions.lock().unwrap().iter_mut().find(|x| x.id == id).unwrap().labels = labels;
                ok(serde_json::json!({}))
            }
            ("GET", "/api/saves") => {
                assert!(query(url, "slot").is_none(), "reads all saves of the game so both autosave and default are seen");
                let rom: u64 = query(url, "rom_id").unwrap().parse().unwrap();
                // RomM answers every save of the game; archival (no slot) and custom user slots stay untouched.
                let mut list: Vec<serde_json::Value> = self.versions.lock().unwrap().iter().filter(|v| v.rom == rom).map(Self::json).collect();
                list.push(serde_json::json!({"id": 999, "rom_id": rom, "slot": null, "updated_at": iso(NOW + 999_999), "content_hash": "00000000000000000000000000000000", "file_size_bytes": 1}));
                list.push(serde_json::json!({"id": 998, "rom_id": rom, "slot": "backup", "updated_at": iso(NOW + 999_998), "content_hash": "11111111111111111111111111111111", "file_size_bytes": 1}));
                ok(serde_json::Value::Array(list))
            }
            ("GET", p) if p.starts_with("/api/roms/") => {
                let rom: u64 = p["/api/roms/".len()..].parse().unwrap();
                ok(serde_json::json!({ "id": rom, "fs_name": "Golden Sun.gba" }))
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
        if path.starts_with("/api/states") {
            self.states.fetch_add(1, Ordering::Relaxed);
            return Fetched::Status(404);
        }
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
        if url.trim_start_matches("http://romm").starts_with("/api/states") {
            self.states.fetch_add(1, Ordering::Relaxed);
            return Answer { status: 404, body: Vec::new() };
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
fn romms_times_are_read_and_anything_else_is_no_time() {
    let now = iso(NOW);
    for (what, text, want) in [
        ("the epoch", "1970-01-01T00:00:00Z", Some(0)),
        ("UTC as an offset", "2026-12-03T23:14:29+00:00", Some(1_796_339_669)),
        ("fractions of a second", "2026-12-03T23:14:29.080817+00:00", Some(1_796_339_669)),
        ("an hour east", "2026-12-04T00:14:29+01:00", Some(1_796_339_669)),
        ("a blank for the T, no zone", "2026-12-03 23:14:29", Some(1_796_339_669)),
        ("a word", "yesterday", None),
        ("our own form", &now, Some(NOW)),
        ("a zone without a colon", "2026-12-04T00:14:29+0100", Some(1_796_339_669)),
        ("a zone of hours only", "2026-12-04T00:14:29+01", Some(1_796_339_669)),
        ("a letter behind the zone", "2026-12-03T23:14:29+0530x", None),
        ("a year past every number", "99999999999999-01-01T00:00:00Z", None),
        ("month 13", "2026-13-01T00:00:00Z", None),
        ("a euro sign in the zone", "2026-12-03T23:14:29+\u{20ac}1", None),
        ("an accent in the zone", "2026-12-03T23:14:29+0\u{e9}", None),
        ("31 February", "2026-02-31T12:00:00Z", None),
        ("29 February of a leap year", "2028-02-29T12:00:00Z", Some(1_835_438_400)),
        ("31 April", "2026-04-31T12:00:00Z", None),
        ("NaN seconds", "2026-03-02T12:00:NaNZ", None),
        ("endless seconds", "2026-03-02T12:00:inf", None),
        ("letters behind the day", "2026-03-02-extraT12:00:30Z", None),
        ("letters behind the seconds", "2026-03-02T12:00:30:garbageZ", None),
        ("digits behind the Z", "2026-03-02T12:00:30Z01", None),
        ("a zone with two colons", "2026-03-02T12:00:30+01::00", None),
        ("the same zone with one", "2026-03-02T12:00:30+01:00", Some(1_772_449_230)),
        ("a zone ending in its colon", "2026-03-02T12:00:30+01:", None),
    ] {
        assert_eq!(parse_time(text), want, "{what}: {text}");
    }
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

/// Settings → Games → RomM → Sync Continue states Off (settings.json, both Pockets): the in-game save goes up on one Pocket
/// and comes down on the other as ever, while no Continue goes up or comes down and RomM is never asked about one. A
/// Continue that waited from before the switch went off is dropped, not retried after every read of the list.
#[test]
fn sync_continue_states_off_keeps_continues_here_while_in_game_saves_sync() {
    use crate::romm_states::{self, Down, Moments, Skip, Up};
    let romm = Romm::default();
    let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
    let switch = |p: &Pocket, off: bool| {
        std::fs::create_dir_all(&p.data).unwrap();
        crate::settings::Settings { onboarded: true, romm_states_off: off, ..Default::default() }.save(&p.data);
        assert_eq!(crate::settings::romm_states(&p.data), !off, "as saved in settings.json");
    };
    let moments = |p: &Pocket| Moments { base: p.data.parent().unwrap().join("states/gba/Golden Sun"), rom: p.data.parent().unwrap().join("roms/gba/Golden Sun.gba"), mark_beside: false };
    let quit = |p: &Pocket, raw: &[u8]| {
        let auto = moments(p).auto();
        std::fs::create_dir_all(auto.parent().unwrap()).unwrap();
        crate::state_file::lay_out(&auto, raw).unwrap();
    };
    let (open, yes) = (Gate::default(), || true);
    let ctx_a = Ctx { net: &romm, server: "http://romm", token: "tok", device_id: Some(a.device), data_dir: &a.data, emulator: "pocket-ui", wanted: &yes, gate: &open };
    let ctx_b = Ctx { device_id: Some(b.device), data_dir: &b.data, ..ctx_a };
    let started = now_secs().saturating_sub(60);
    switch(&a, true);
    switch(&b, true);

    a.play(b"golden sun, chapter 3", NOW);
    quit(&a, b"gpSP moment after chapter 3");
    assert!(!romm_states::note_session(&a.data, ROM, "gpsp", &moments(&a), started), "off: no Continue waits to go up");
    assert_eq!(a.sync(&romm), Outcome::Sent, "the in-game save goes up all the same");
    let word = romm_states::save_word(Some(b"golden sun, chapter 3"));
    let up = romm_states::send_pending(&ctx_a, ROM, &|_| Some(moments(&a)), &word, true);
    assert_eq!(up, Up::Nothing);

    assert_eq!(b.sync(&romm), Outcome::Fetched { from: Some("RG35XX Plus".into()) }, "and comes down on the other Pocket");
    assert_eq!(b.save().as_deref(), Some(&b"golden sun, chapter 3"[..]));
    let down = romm_states::before_start(&ctx_b, ROM, "gpsp", &moments(&b), None, &word, &AtomicBool::new(false));
    assert_eq!(down, Down::Skipped(Skip::Off));
    assert!(!moments(&b).auto().exists(), "no Continue came");
    assert_eq!(romm.states.load(Ordering::Relaxed), 0, "RomM was never asked about a Continue");

    // A Continue noted while it was on, then the switch went off before it went up: dropped at its next sync.
    switch(&a, false);
    quit(&a, b"gpSP moment, more play");
    assert!(romm_states::note_session(&a.data, ROM, "gpsp", &moments(&a), started));
    assert_eq!(romm_states::Book::load(&a.data).pending(), vec![ROM]);
    switch(&a, true);
    assert_eq!(romm_states::send_pending(&ctx_a, ROM, &|_| Some(moments(&a)), &word, true), Up::Nothing);
    assert!(romm_states::Book::load(&a.data).pending().is_empty(), "nothing left to retry");
    assert_eq!(romm.states.load(Ordering::Relaxed), 0);
    assert_eq!(a.sync(&romm), Outcome::Same, "the save sync goes on as before");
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

/// Whatever keeps curl from the server, the save here stays as it is, waits, and goes up once there is a way again.
#[test]
fn a_save_waits_whatever_curl_ends_with() {
    for (exit, why) in [
        (None, Failure::NoTool),
        (Some(6), Failure::UnknownName),
        (Some(7), Failure::Unreachable),
        (Some(28), Failure::Unreachable),
        (Some(60), Failure::Untrusted),
    ] {
        let bin = tempfile::tempdir().unwrap();
        if let Some(code) = exit {
            crate::testutil::write_executable(&bin.path().join("curl"), format!("#!/bin/sh\nexit {code}\n"));
        }
        let curl = crate::romm_net::Curl::found_in(bin.path(), true);
        let a = Pocket::new("dev-a");
        a.play(b"level 3", NOW);
        let (open, yes) = (Gate::default(), || true);
        let ctx = Ctx { net: &curl, server: "http://romm", token: "tok", device_id: Some(a.device), data_dir: &a.data, emulator: "pocket-ui", wanted: &yes, gate: &open };
        assert_eq!(sync_game(&ctx, ROM, &a.place), Outcome::Waiting(why), "curl {exit:?}");
        assert_eq!(a.save().as_deref(), Some(&b"level 3"[..]), "curl {exit:?}: the save is untouched");
        assert_eq!(Book::load(&a.data).waiting(), [ROM], "curl {exit:?}: it waits");
        let romm = Romm::default();
        assert_eq!(a.sync(&romm), Outcome::Sent, "curl {exit:?}: it goes with the next sync");
        assert_eq!(romm.newest(ROM).unwrap().bytes, b"level 3");
    }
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
    place.install(b"RomM's", 0, &|| Ok(())).unwrap();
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
    assert!(place.install(b"RomM's", 0, &|| Ok(())).is_err());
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
    fn install(&self, bytes: &[u8], at: u64, still: &dyn Fn() -> Result<(), String>) -> Result<(), String> {
        self.0.install(bytes, at, still)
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

#[test]
fn romm_552_default_slot_beats_older_autosave_and_uploads_to_default() {
    #[derive(Clone)]
    struct Row {
        id: u64,
        slot: Option<String>,
        bytes: Vec<u8>,
        updated: u64,
        device: Option<String>,
        labels: Vec<String>,
    }
    struct SlotServer {
        rows: Mutex<Vec<Row>>,
        next_id: AtomicU64,
        last_upload_url: Mutex<Option<String>>,
    }
    impl SlotServer {
        fn new(rows: Vec<Row>) -> Self {
            let max_id = rows.iter().map(|r| r.id).max().unwrap_or(0);
            Self { rows: Mutex::new(rows), next_id: AtomicU64::new(max_id + 1), last_upload_url: Mutex::new(None) }
        }
    }
    impl Net for SlotServer {
        fn call(&self, method: &str, url: &str, _token: Option<&str>, json: Option<&str>) -> Answer {
            let path = url.trim_start_matches("http://romm").split('?').next().unwrap();
            let ok = |v: serde_json::Value| Answer { status: 200, body: v.to_string().into_bytes() };
            match (method, path) {
                ("GET", "/api/saves") => {
                    let slot_filter = query(url, "slot");
                    let list: Vec<serde_json::Value> = self
                        .rows
                        .lock()
                        .unwrap()
                        .iter()
                        .filter(|r| slot_filter.is_none_or(|f| r.slot.as_deref() == Some(f)))
                        .map(|r| {
                            serde_json::json!({
                                "id": r.id, "rom_id": ROM, "file_name": format!("Game [{}].srm", r.id),
                                "file_size_bytes": r.bytes.len(), "updated_at": iso(r.updated),
                                "content_hash": crate::md5::hex(&r.bytes), "slot": r.slot,
                                "origin_device_id": r.device, "missing_from_fs": false, "labels": r.labels,
                            })
                        })
                        .collect();
                    ok(serde_json::Value::Array(list))
                }
                ("PUT", p) if p.starts_with("/api/saves/") && p.ends_with("/labels") => {
                    let id: u64 = p["/api/saves/".len()..p.len() - "/labels".len()].parse().unwrap();
                    let v: serde_json::Value = serde_json::from_str(json.unwrap()).unwrap();
                    let labels: Vec<String> = v["labels"].as_array().unwrap().iter().map(|l| l.as_str().unwrap().to_string()).collect();
                    if let Some(r) = self.rows.lock().unwrap().iter_mut().find(|x| x.id == id) {
                        r.labels = labels;
                    }
                    ok(serde_json::json!({}))
                }
                ("GET", p) if p == format!("/api/roms/{ROM}") => ok(serde_json::json!({ "id": ROM, "fs_name": "Golden Sun.gba" })),
                ("GET", p) if p.starts_with("/api/devices/") => match &p["/api/devices/".len()..] {
                    "dev-chrome" => ok(serde_json::json!({ "name": "Chrome on Android" })),
                    "dev-a" => ok(serde_json::json!({ "name": "pocket-ui (RG40XX V)" })),
                    _ => Answer { status: 404, body: Vec::new() },
                },
                _ => Answer { status: 404, body: Vec::new() },
            }
        }
        fn fetch(&self, url: &str, _token: &str, part: &Path, _size: u64, _stop: &AtomicBool, _progress: &(dyn Fn(u64) + Sync)) -> Fetched {
            let path = url.trim_start_matches("http://romm").split('?').next().unwrap();
            let id: u64 = path.trim_start_matches("/api/saves/").trim_end_matches("/content").parse().unwrap();
            let Some(r) = self.rows.lock().unwrap().iter().find(|r| r.id == id).cloned() else { return Fetched::Status(404) };
            std::fs::write(part, &r.bytes).unwrap();
            Fetched::Done
        }
        fn upload(&self, url: &str, _token: &str, _field: &str, _name: &str, file: &Path) -> Answer {
            *self.last_upload_url.lock().unwrap() = Some(url.to_string());
            let bytes = std::fs::read(file).unwrap();
            let id = self.next_id.fetch_add(1, Ordering::Relaxed);
            let slot = query(url, "slot").map(str::to_string);
            let device = query(url, "device_id").map(str::to_string);
            let row = Row { id, slot, bytes, updated: NOW + 10_000, device, labels: Vec::new() };
            let body = serde_json::json!({ "id": row.id }).to_string().into_bytes();
            self.rows.lock().unwrap().push(row);
            Answer { status: 200, body }
        }
    }

    let server = SlotServer::new(vec![
        // 10 h old legacy autosave without device attribution ("Older client").
        Row { id: 1, slot: Some("autosave".into()), bytes: b"old-10h-save".to_vec(), updated: NOW - 36_000, device: None, labels: Vec::new() },
        // 12 min ago RomM 5.5.2 default save from Chrome on Android.
        Row { id: 2, slot: Some("default".into()), bytes: b"fresh-chrome-save".to_vec(), updated: NOW - 720, device: Some("dev-chrome".into()), labels: Vec::new() },
        // Newer explicit custom backup slot and unslotted archive must both be ignored.
        Row { id: 3, slot: Some("backup".into()), bytes: b"custom-slot-save".to_vec(), updated: NOW + 500, device: Some("dev-chrome".into()), labels: Vec::new() },
        Row { id: 4, slot: None, bytes: b"manual-archive".to_vec(), updated: NOW + 600, device: Some("dev-chrome".into()), labels: Vec::new() },
        // 0-byte ghost in default slot must be skipped.
        Row { id: 5, slot: Some("default".into()), bytes: Vec::new(), updated: NOW + 700, device: Some("dev-chrome".into()), labels: Vec::new() },
    ]);
    let open = Gate::default();

    // 1. Fresh download on Pocket A fetches Chrome on Android's newer default save, not the 10 h old autosave.
    let a = Pocket::new("dev-a");
    let ctx_a = Ctx { net: &server, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &a.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx_a, ROM, &a.place), Outcome::Fetched { from: Some("Chrome on Android".into()) });
    assert_eq!(a.save().as_deref(), Some(&b"fresh-chrome-save"[..]));

    // 2. Pocket B already holding the 10 h old autosave gets the newer default save instead of falsely reporting Same.
    let b = Pocket::new("dev-b");
    b.play(b"old-10h-save", NOW - 36_000);
    update_book(&b.data, |bk| {
        bk.games.insert(ROM, Base { md5: crate::md5::hex(b"old-10h-save"), id: 1, ..Base::default() });
    });
    let ctx_b = Ctx { net: &server, server: "http://romm", token: "tok", device_id: Some("dev-b"), data_dir: &b.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx_b, ROM, &b.place), Outcome::Fetched { from: Some("Chrome on Android".into()) });
    assert_eq!(b.save().as_deref(), Some(&b"fresh-chrome-save"[..]));

    // 3. Playing further on Pocket A uploads into the active `default` slot with device_id and labels it.
    a.play(b"pocket-progress", NOW + 1_000);
    assert_eq!(sync_game(&ctx_a, ROM, &a.place), Outcome::Sent);
    let up_url = server.last_upload_url.lock().unwrap().clone().expect("upload sent");
    assert_eq!(query(&up_url, "slot"), Some("default"), "uploads into active default slot: {up_url}");
    assert_eq!(query(&up_url, "device_id"), Some("dev-a"), "carries device_id: {up_url}");
    let uploaded = server.rows.lock().unwrap().iter().find(|r| r.bytes == b"pocket-progress").cloned().expect("uploaded row");
    assert!(uploaded.labels.iter().any(|l| l.starts_with(PLAYED)), "played label applied to default-slot upload");
}

/// Full RomM 5.5.2 in-memory test server supporting multiple channels, `rom_file_id` / `channel_file_id`,
/// native `POST /api/snapshots` (atomic `expected_current_id`, state-bank inheritance via `parent_snapshot_id`,
/// Hardcore downgrade guard, branching on 409) and legacy `POST /api/saves` (including RomM 5.5.2's bridge race).
#[derive(Clone)]
struct R55Row {
    id: u64,
    slot: Option<String>,
    channel_id: Option<String>,
    emulator: Option<String>,
    core: Option<String>,
    bytes: Vec<u8>,
    updated: u64,
    device: Option<String>,
    labels: Vec<String>,
    missing: bool,
}

#[derive(Clone)]
struct R55Snap {
    id: u64,
    parent_id: Option<u64>,
    save_id: u64,
    created: u64,
    device_id: Option<String>,
    device_name: Option<String>,
    shape: &'static str,
    format: &'static str,
    is_hardcore: bool,
    /// State bank `core -> slot -> hash` carried across snapshots via `parent_snapshot_id`.
    states: BTreeMap<String, BTreeMap<String, String>>,
}

#[derive(Clone)]
struct R55Channel {
    id: String,
    label: String,
    is_own: bool,
    is_hardcore: bool,
    rom_file_id: Option<u64>,
    current: Option<R55Snap>,
}

#[derive(Clone)]
struct R55File {
    id: u64,
    file_name: String,
    size: u64,
    md5: Option<String>,
}

#[derive(Clone)]
enum R55DetailOverride {
    Normal,
    Status(u16, Vec<u8>),
    Raw200(Vec<u8>),
}

#[derive(Clone)]
struct R55SneakBrowserPush {
    channel_id: String,
    bytes: Vec<u8>,
    created: u64,
    states: BTreeMap<String, BTreeMap<String, String>>,
    make_hardcore: bool,
}

#[derive(Clone)]
struct R55SneakCreateChannel {
    channel_id: String,
    label: String,
    rom_file_id: Option<u64>,
    created_at: String,
    bytes: Vec<u8>,
    device_id: Option<String>,
    device_name: Option<String>,
}

struct Romm55Server {
    rows: Mutex<Vec<R55Row>>,
    channels: Mutex<Vec<R55Channel>>,
    channel_created_at: Mutex<HashMap<String, String>>,
    files: Mutex<Vec<R55File>>,
    file_categories: Mutex<HashMap<u64, String>>,
    channel_file_id: Mutex<Option<u64>>,
    detail_override: Mutex<R55DetailOverride>,
    /// Optional `rom_user.user_id` reported in `GET /api/roms/{id}` (RomM returns `-1` when no row exists yet).
    rom_user_id: Mutex<Option<i64>>,
    /// Numeric user ID returned by `GET /api/users/me` (None simulates 403 without `me.read`).
    me_user_id: Mutex<Option<u64>>,
    /// Empty `/api/saves` simulation (still serves `GET /api/saves/{id}/content` from `rows`).
    hide_saves_list: AtomicBool,
    /// When set, a snapshot push returns 201 and appends a legacy row matching the bytes, but leaves `channel.current` stuck.
    freeze_current_with_legacy_decoy: AtomicBool,
    /// Simulated browser push arriving right between Pocket's check and commit.
    sneak_push: Mutex<Option<R55SneakBrowserPush>>,
    /// Simulated parallel first-upload channel creation arriving right before Pocket's push commits.
    sneak_create_channel: Mutex<Option<R55SneakCreateChannel>>,
    /// Device -> base_snapshot_id (for modeling legacy `_slot_moved_on` + `hold_legacy_upload` bridge race).
    bases: Mutex<HashMap<String, u64>>,
    legacy_uploads: AtomicU64,
    snapshot_uploads: AtomicU64,
    reject_next_snapshot: AtomicBool,
    users_me_calls: AtomicU64,
    last_manifest: Mutex<Option<serde_json::Value>>,
    next_save: AtomicU64,
    next_snap: AtomicU64,
}

impl Romm55Server {
    fn new(rows: Vec<R55Row>, channels: Vec<R55Channel>, files: Vec<R55File>, channel_file_id: Option<u64>) -> Self {
        Self {
            rows: Mutex::new(rows),
            channels: Mutex::new(channels),
            channel_created_at: Mutex::new(HashMap::new()),
            files: Mutex::new(files),
            file_categories: Mutex::new(HashMap::new()),
            channel_file_id: Mutex::new(channel_file_id),
            detail_override: Mutex::new(R55DetailOverride::Normal),
            rom_user_id: Mutex::new(Some(-1)),
            me_user_id: Mutex::new(Some(42)),
            hide_saves_list: AtomicBool::new(false),
            freeze_current_with_legacy_decoy: AtomicBool::new(false),
            sneak_push: Mutex::new(None),
            sneak_create_channel: Mutex::new(None),
            bases: Mutex::new(HashMap::new()),
            legacy_uploads: AtomicU64::new(0),
            snapshot_uploads: AtomicU64::new(0),
            reject_next_snapshot: AtomicBool::new(false),
            users_me_calls: AtomicU64::new(0),
            last_manifest: Mutex::new(None),
            next_save: AtomicU64::new(100),
            next_snap: AtomicU64::new(200),
        }
    }

    fn channel(&self, cid: &str) -> Option<R55Channel> {
        self.channels.lock().unwrap().iter().find(|c| c.id.eq_ignore_ascii_case(cid)).cloned()
    }

    fn create_channel_with_save(&self, create: R55SneakCreateChannel) -> u64 {
        let save_id = self.next_save.fetch_add(1, Ordering::Relaxed);
        let snap_id = self.next_snap.fetch_add(1, Ordering::Relaxed);
        let created_secs = parse_time(&create.created_at).unwrap_or(NOW + 1_500);
        self.rows.lock().unwrap().push(R55Row {
            id: save_id,
            slot: None,
            channel_id: Some(create.channel_id.clone()),
            emulator: Some("gambatte".into()),
            core: Some("gambatte".into()),
            bytes: create.bytes,
            updated: created_secs,
            device: create.device_id.clone(),
            labels: Vec::new(),
            missing: false,
        });
        self.channel_created_at.lock().unwrap().insert(create.channel_id.clone(), create.created_at);
        self.channels.lock().unwrap().push(R55Channel {
            id: create.channel_id,
            label: create.label,
            is_own: true,
            is_hardcore: false,
            rom_file_id: create.rom_file_id,
            current: Some(R55Snap {
                id: snap_id,
                parent_id: None,
                save_id,
                created: created_secs,
                device_id: create.device_id,
                device_name: create.device_name,
                shape: "SINGLE",
                format: "native",
                is_hardcore: false,
                states: BTreeMap::new(),
            }),
        });
        snap_id
    }

    fn current_bytes(&self, cid: &str) -> Option<Vec<u8>> {
        let ch = self.channel(cid)?;
        let sid = ch.current?.save_id;
        self.rows.lock().unwrap().iter().find(|r| r.id == sid).map(|r| r.bytes.clone())
    }

    fn browser_push(&self, push: R55SneakBrowserPush) -> u64 {
        let save_id = self.next_save.fetch_add(1, Ordering::Relaxed);
        let snap_id = self.next_snap.fetch_add(1, Ordering::Relaxed);
        self.rows.lock().unwrap().push(R55Row {
            id: save_id,
            slot: None,
            channel_id: Some(push.channel_id.clone()),
            emulator: Some("gambatte".into()),
            core: Some("gambatte".into()),
            bytes: push.bytes,
            updated: push.created,
            device: Some("dev-chrome".into()),
            labels: Vec::new(),
            missing: false,
        });
        let mut channels = self.channels.lock().unwrap();
        if let Some(ch) = channels.iter_mut().find(|c| c.id == push.channel_id) {
            let parent_id = ch.current.as_ref().map(|s| s.id);
            if push.make_hardcore {
                ch.is_hardcore = true;
            }
            ch.current = Some(R55Snap {
                id: snap_id,
                parent_id,
                save_id,
                created: push.created,
                device_id: Some("dev-chrome".into()),
                device_name: Some("Chrome on Android".into()),
                shape: "SINGLE",
                format: "native",
                is_hardcore: ch.is_hardcore,
                states: push.states,
            });
        }
        snap_id
    }

    fn snap_json(rows: &[R55Row], s: &R55Snap, channel_id: &str) -> serde_json::Value {
        let save_json = if s.save_id == 0 {
            serde_json::Value::Null
        } else {
            let r = rows.iter().find(|r| r.id == s.save_id).unwrap();
            serde_json::json!({
                "id": r.id,
                "file_size_bytes": r.bytes.len(),
                "content_hash": crate::md5::hex(&r.bytes),
                "shape": s.shape,
                "format": s.format,
                "emulator": r.emulator,
                "core": r.core,
            })
        };
        let states: serde_json::Map<String, serde_json::Value> = s
            .states
            .iter()
            .map(|(core, slots)| {
                let m: serde_json::Map<String, serde_json::Value> = slots
                    .iter()
                    .map(|(slot, h)| (slot.clone(), serde_json::json!({ "id": 1, "file_name": format!("{slot}.state"), "file_size_bytes": 16, "content_hash": h })))
                    .collect();
                (core.clone(), serde_json::Value::Object(m))
            })
            .collect();
        serde_json::json!({
            "id": s.id,
            "parent_snapshot_id": s.parent_id,
            "channel_id": channel_id,
            "is_hardcore": s.is_hardcore,
            "created_at": iso(s.created),
            "device": s.device_id.as_ref().map(|id| serde_json::json!({ "id": id, "name": s.device_name, "is_own": true })),
            "save": save_json,
            "states": serde_json::Value::Object(states),
        })
    }
}

impl Net for Romm55Server {
    fn call(&self, method: &str, url: &str, _token: Option<&str>, json: Option<&str>) -> Answer {
        let path = url.trim_start_matches("http://romm").split('?').next().unwrap();
        let ok = |v: serde_json::Value| Answer { status: 200, body: v.to_string().into_bytes() };
        match (method, path) {
            ("GET", "/api/saves") => {
                if self.hide_saves_list.load(Ordering::Relaxed) {
                    return ok(serde_json::Value::Array(Vec::new()));
                }
                let slot_filter = query(url, "slot");
                let list: Vec<serde_json::Value> = self
                    .rows
                    .lock()
                    .unwrap()
                    .iter()
                    .filter(|r| slot_filter.is_none_or(|f| r.slot.as_deref() == Some(f)))
                    .map(|r| {
                        serde_json::json!({
                            "id": r.id, "rom_id": ROM, "file_name": format!("Game [{}].srm", r.id),
                            "file_size_bytes": r.bytes.len(), "updated_at": iso(r.updated),
                            "content_hash": crate::md5::hex(&r.bytes), "slot": r.slot,
                            "channel_id": r.channel_id, "emulator": r.emulator,
                            "origin_device_id": r.device, "missing_from_fs": r.missing, "labels": r.labels,
                        })
                    })
                    .collect();
                ok(serde_json::Value::Array(list))
            }
            ("GET", p) if p == format!("/api/roms/{ROM}") => {
                match self.detail_override.lock().unwrap().clone() {
                    R55DetailOverride::Status(code, body) => return Answer { status: code, body },
                    R55DetailOverride::Raw200(body) => return Answer { status: 200, body },
                    R55DetailOverride::Normal => {}
                }
                let rows = self.rows.lock().unwrap();
                let created_map = self.channel_created_at.lock().unwrap();
                let channels: Vec<serde_json::Value> = self
                    .channels
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|ch| {
                        serde_json::json!({
                            "id": ch.id,
                            "label": ch.label,
                            "is_own": ch.is_own,
                            "is_hardcore": ch.is_hardcore,
                            "rom_id": ROM,
                            "rom_file_id": ch.rom_file_id,
                            "created_at": created_map.get(&ch.id),
                            "current_snapshot_id": ch.current.as_ref().map(|s| s.id),
                            "current": ch.current.as_ref().map(|s| Self::snap_json(&rows, s, &ch.id)),
                        })
                    })
                    .collect();
                drop(created_map);
                let cats = self.file_categories.lock().unwrap();
                let files: Vec<serde_json::Value> = self
                    .files
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|f| {
                        let mut obj = serde_json::json!({
                            "id": f.id, "file_name": f.file_name, "file_size_bytes": f.size,
                            "md5_hash": f.md5, "missing_from_fs": false,
                        });
                        if let Some(cat) = cats.get(&f.id) {
                            obj["category"] = serde_json::json!(cat);
                        }
                        obj
                    })
                    .collect();
                drop(cats);
                let mut body = serde_json::json!({
                    "id": ROM,
                    "is_physical": false,
                    "channel_file_id": *self.channel_file_id.lock().unwrap(),
                    "files": files,
                    "user_channels": channels,
                });
                if let Some(ruid) = *self.rom_user_id.lock().unwrap() {
                    body["rom_user"] = serde_json::json!({ "id": ruid, "user_id": ruid, "rom_id": ROM });
                }
                ok(body)
            }
            ("GET", "/api/users/me") => {
                self.users_me_calls.fetch_add(1, Ordering::Relaxed);
                match *self.me_user_id.lock().unwrap() {
                    Some(uid) => ok(serde_json::json!({ "id": uid, "username": format!("user-{uid}") })),
                    None => Answer { status: 403, body: br#"{"detail":"Missing scope me.read"}"#.to_vec() },
                }
            }
            ("PUT", p) if p.starts_with("/api/saves/") && p.ends_with("/labels") => {
                let id: u64 = p["/api/saves/".len()..p.len() - "/labels".len()].parse().unwrap();
                let v: serde_json::Value = serde_json::from_str(json.unwrap()).unwrap();
                let labels: Vec<String> = v["labels"].as_array().unwrap().iter().map(|l| l.as_str().unwrap().to_string()).collect();
                if let Some(r) = self.rows.lock().unwrap().iter_mut().find(|x| x.id == id) {
                    r.labels = labels;
                }
                ok(serde_json::json!({}))
            }
            ("GET", p) if p.starts_with("/api/devices/") => match &p["/api/devices/".len()..] {
                "dev-chrome" => ok(serde_json::json!({ "name": "Chrome on Android" })),
                "dev-a" => ok(serde_json::json!({ "name": "pocket-ui (RG40XX V)" })),
                "dev-b" => ok(serde_json::json!({ "name": "pocket-ui (TrimUI Brick)" })),
                _ => Answer { status: 404, body: Vec::new() },
            },
            _ => Answer { status: 404, body: Vec::new() },
        }
    }

    fn fetch(&self, url: &str, _token: &str, part: &Path, _size: u64, _stop: &AtomicBool, _progress: &(dyn Fn(u64) + Sync)) -> Fetched {
        let path = url.trim_start_matches("http://romm").split('?').next().unwrap();
        let id: u64 = path.trim_start_matches("/api/saves/").trim_end_matches("/content").parse().unwrap();
        let Some(r) = self.rows.lock().unwrap().iter().find(|r| r.id == id).cloned() else { return Fetched::Status(404) };
        std::fs::write(part, &r.bytes).unwrap();
        if let Some(dev) = query(url, "device_id") {
            let channels = self.channels.lock().unwrap();
            if let Some(cur) = channels.iter().filter_map(|c| c.current.as_ref()).find(|s| s.save_id == r.id) {
                self.bases.lock().unwrap().insert(dev.to_string(), cur.id);
            }
        }
        Fetched::Done
    }

    fn upload(&self, url: &str, _token: &str, _field: &str, _name: &str, file: &Path) -> Answer {
        // Faithfully models RomM 5.5.2 legacy `POST /api/saves`: early `_slot_moved_on` check runs BEFORE file write,
        // then `hold_legacy_upload` re-reads the channel's current and adopts the legacy upload on top of whatever current
        // arrived during the file write!
        self.legacy_uploads.fetch_add(1, Ordering::Relaxed);
        let bytes = std::fs::read(file).unwrap();
        let slot = query(url, "slot").map(str::to_string);
        let emu = query(url, "emulator").map(str::to_string);
        let dev = query(url, "device_id").map(str::to_string);
        let overwrite = query(url, "overwrite") == Some("true");
        let target_cid = self
            .channels
            .lock()
            .unwrap()
            .iter()
            .find(|c| c.is_own && c.label.eq_ignore_ascii_case("default"))
            .map(|c| c.id.clone());
        if let (Some(d), false, Some(cid)) = (dev.as_deref(), overwrite, target_cid.as_deref()) {
            if let Some(cur) = self.channel(cid).and_then(|c| c.current) {
                let base = self.bases.lock().unwrap().get(d).copied();
                if base != Some(cur.id) {
                    return Answer { status: 409, body: br#"{"detail":"Slot has a newer save since your last sync"}"#.to_vec() };
                }
            }
        }
        // Sneak browser push lands DURING the file write (after early `_slot_moved_on`, before `hold_legacy_upload`!).
        if let Some(sneak) = self.sneak_push.lock().unwrap().take() {
            self.browser_push(sneak);
        }
        let id = self.next_save.fetch_add(1, Ordering::Relaxed);
        let updated = NOW + 2_000;
        self.rows.lock().unwrap().push(R55Row {
            id,
            slot,
            channel_id: target_cid.clone(),
            emulator: emu,
            core: None,
            bytes,
            updated,
            device: dev.clone(),
            labels: Vec::new(),
            missing: false,
        });
        if let Some(cid) = target_cid {
            let mut channels = self.channels.lock().unwrap();
            if let Some(ch) = channels.iter_mut().find(|c| c.id == cid) {
                if !ch.is_hardcore {
                    if let Some(cur) = ch.current.clone() {
                        let snap_id = self.next_snap.fetch_add(1, Ordering::Relaxed);
                        ch.current = Some(R55Snap {
                            id: snap_id,
                            parent_id: Some(cur.id),
                            save_id: id,
                            created: updated,
                            device_id: dev.clone(),
                            device_name: Some("pocket-ui (RG40XX V)".into()),
                            shape: "SINGLE",
                            format: "native",
                            is_hardcore: false,
                            states: cur.states,
                        });
                        if let Some(d) = dev {
                            self.bases.lock().unwrap().insert(d, snap_id);
                        }
                    }
                }
            }
        }
        Answer { status: 200, body: serde_json::json!({ "id": id }).to_string().into_bytes() }
    }

    fn upload_with_fields(&self, url: &str, _token: &str, fields: &[(&str, &str)], field: &str, _name: &str, file: &Path) -> Answer {
        let path = url.trim_start_matches("http://romm").split('?').next().unwrap();
        assert_eq!(path, "/api/snapshots", "native snapshot push must hit /api/snapshots");
        assert_eq!(field, "save", "native snapshot push must name the file part `save`");
        self.snapshot_uploads.fetch_add(1, Ordering::Relaxed);
        if self.reject_next_snapshot.swap(false, Ordering::Relaxed) {
            return Answer { status: 503, body: Vec::new() };
        }

        let manifest_str = fields.iter().find(|(k, _)| *k == "manifest").expect("manifest part required").1;
        let manifest: serde_json::Value = serde_json::from_str(manifest_str).expect("valid manifest JSON");
        *self.last_manifest.lock().unwrap() = Some(manifest.clone());

        // Sneak browser push or parallel first-channel creation lands right before the server acquires the channel lock!
        if let Some(sneak) = self.sneak_push.lock().unwrap().take() {
            self.browser_push(sneak);
        }
        if let Some(create) = self.sneak_create_channel.lock().unwrap().take() {
            self.create_channel_with_save(create);
        }

        let bytes = std::fs::read(file).unwrap();
        let want_hash = manifest["save"]["hash"].as_str().expect("save.hash");
        assert_eq!(crate::md5::hex(&bytes), want_hash, "uploaded bytes must match manifest hash");
        assert_eq!(manifest["save"]["shape"].as_str(), Some("SINGLE"));
        assert_eq!(manifest["save"]["format"].as_str(), Some("native"));
        assert!(manifest.as_object().unwrap().contains_key("expected_current_id"), "must send explicit expected_current_id");
        let expected_current_id = manifest["expected_current_id"].as_u64();
        let parent_snapshot_id = manifest["parent_snapshot_id"].as_u64();
        let req_rom_file_id = manifest.get("rom_file_id").and_then(|v| v.as_u64());
        let req_cid = manifest.get("channel_id").and_then(|v| v.as_str()).map(str::to_string);
        let req_label = manifest.get("label").and_then(|v| v.as_str()).filter(|l| !l.trim().is_empty()).map(str::to_string);
        let is_hardcore = manifest.get("is_hardcore").and_then(|v| v.as_bool()).unwrap_or(false);
        let approve_downgrade = manifest.get("approve_hardcore_downgrade").and_then(|v| v.as_bool()).unwrap_or(false);
        let dev = query(url, "device_id").map(str::to_string);

        // Mirror RomM 5.5.2 `_target_channel` + `_lock_or_create_channel`: an explicit `channel_id` locks an existing
        // channel if present, or creates a new channel with that exact UUID when `label` is supplied (422 without label).
        let mut channels = self.channels.lock().unwrap();
        let existing_idx = req_cid
            .as_deref()
            .and_then(|cid| channels.iter().position(|c| c.id.eq_ignore_ascii_case(cid)));
        let ch = if let Some(idx) = existing_idx {
            let c = &mut channels[idx];
            if c.rom_file_id.is_some() && c.rom_file_id != req_rom_file_id {
                return Answer { status: 422, body: br#"{"detail":{"rom_file_id":"the channel belongs to another game"}}"#.to_vec() };
            }
            c
        } else {
            let Some(label) = req_label else {
                return Answer { status: 422, body: br#"{"detail":{"manifest":"a new channel needs a label"}}"#.to_vec() };
            };
            let new_cid = req_cid.unwrap_or_else(|| format!("00000000-0000-7000-8000-{:012}", self.next_snap.load(Ordering::Relaxed)));
            self.channel_created_at
                .lock()
                .unwrap()
                .entry(new_cid.clone())
                .or_insert_with(|| iso(NOW + 2_000));
            channels.push(R55Channel {
                id: new_cid,
                label,
                is_own: true,
                is_hardcore: false,
                rom_file_id: req_rom_file_id,
                current: None,
            });
            channels.last_mut().unwrap()
        };

        // Mirror RomM 5.5.2 `_commit` unchanged fast-path: identical save hash + hardcore flag returns 200 UNCHANGED.
        if let Some(cur) = ch.current.clone() {
            let rows_guard = self.rows.lock().unwrap();
            let cur_same_bytes = rows_guard.iter().find(|r| r.id == cur.save_id).is_some_and(|r| r.bytes == bytes);
            if cur_same_bytes && cur.is_hardcore == is_hardcore {
                let body = Self::snap_json(&rows_guard, &cur, &ch.id);
                if let Some(d) = dev {
                    self.bases.lock().unwrap().insert(d, cur.id);
                }
                return Answer { status: 200, body: body.to_string().into_bytes() };
            }
        }

        let cur_snap_id = ch.current.as_ref().map(|s| s.id);
        let stale = cur_snap_id != expected_current_id;
        if !stale && ch.is_hardcore && !is_hardcore && !approve_downgrade {
            return Answer { status: 409, body: br#"{"hardcore_downgrade":true}"#.to_vec() };
        }

        // Carry parent snapshot's state bank forward (mirroring RomM 5.5.2 `manifest::resolve`).
        let carried_states = ch
            .current
            .as_ref()
            .filter(|s| parent_snapshot_id == Some(s.id))
            .map(|s| s.states.clone())
            .unwrap_or_default();

        let save_id = self.next_save.fetch_add(1, Ordering::Relaxed);
        let snap_id = self.next_snap.fetch_add(1, Ordering::Relaxed);
        let updated = NOW + 2_000;
        let ch_id = ch.id.clone();
        self.rows.lock().unwrap().push(R55Row {
            id: save_id,
            slot: None,
            channel_id: Some(ch_id.clone()),
            emulator: manifest.get("emulator").and_then(|v| v.as_str()).map(str::to_string),
            core: manifest.get("core").and_then(|v| v.as_str()).map(str::to_string),
            bytes: bytes.clone(),
            updated,
            device: dev.clone(),
            labels: Vec::new(),
            missing: false,
        });
        let new_snap = R55Snap {
            id: snap_id,
            parent_id: parent_snapshot_id,
            save_id,
            created: updated,
            device_id: dev.clone(),
            device_name: match dev.as_deref() {
                Some("dev-a") => Some("pocket-ui (RG40XX V)".into()),
                Some("dev-b") => Some("pocket-ui (TrimUI Brick)".into()),
                _ => None,
            },
            shape: "SINGLE",
            format: "native",
            is_hardcore,
            states: carried_states,
        };
        let rows_guard = self.rows.lock().unwrap();
        if stale {
            // Concurrent push moved current: keep `ch.current` untouched, store ours as a branch, return 409.
            let body = serde_json::json!({
                "current": ch.current.as_ref().map(|s| Self::snap_json(&rows_guard, s, &ch_id)),
                "branch": Self::snap_json(&rows_guard, &new_snap, &ch_id),
                "reason": "moved",
            });
            return Answer { status: 409, body: body.to_string().into_bytes() };
        }
        let body = Self::snap_json(&rows_guard, &new_snap, &ch_id);
        drop(rows_guard);

        if self.freeze_current_with_legacy_decoy.load(Ordering::Relaxed) {
            // Decoy: add a newer legacy `default` row with our bytes while leaving `ch.current` on the older snapshot.
            let decoy_id = self.next_save.fetch_add(1, Ordering::Relaxed);
            self.rows.lock().unwrap().push(R55Row {
                id: decoy_id,
                slot: Some("default".into()),
                channel_id: Some(ch_id),
                emulator: Some("pocket-ui".into()),
                core: None,
                bytes,
                updated: updated + 60,
                device: dev,
                labels: Vec::new(),
                missing: false,
            });
        } else {
            ch.current = Some(new_snap);
            ch.is_hardcore = is_hardcore;
            if let Some(d) = dev {
                self.bases.lock().unwrap().insert(d, snap_id);
            }
        }
        Answer { status: 201, body: body.to_string().into_bytes() }
    }
}

#[test]
fn romm_552_default_channel_snapshots_sync_bidirectionally_with_web_player() {
    let server = Romm55Server::new(
        vec![
            // 10 h old legacy autosave row ("Older client").
            R55Row { id: 1, slot: Some("autosave".into()), channel_id: Some("ch-default".into()), emulator: Some("pocket-ui".into()), core: None, bytes: b"older-client-10h".to_vec(), updated: NOW - 36_000, device: None, labels: Vec::new(), missing: false },
            // 12 min ago EmulatorJS snapshot row in default channel (`slot: null`, `emulator: gambatte`).
            R55Row { id: 2, slot: None, channel_id: Some("ch-default".into()), emulator: Some("gambatte".into()), core: Some("gambatte".into()), bytes: b"chrome-android-12m".to_vec(), updated: NOW - 720, device: Some("dev-chrome".into()), labels: Vec::new(), missing: false },
            // Newer custom channel snapshot & manual backup must stay untouched.
            R55Row { id: 3, slot: None, channel_id: Some("ch-custom".into()), emulator: Some("gambatte".into()), core: Some("gambatte".into()), bytes: b"custom-channel".to_vec(), updated: NOW + 50, device: Some("dev-chrome".into()), labels: Vec::new(), missing: false },
            R55Row { id: 4, slot: None, channel_id: None, emulator: Some("gambatte".into()), core: None, bytes: b"manual-backup".to_vec(), updated: NOW + 60, device: Some("dev-chrome".into()), labels: Vec::new(), missing: false },
        ],
        vec![
            R55Channel {
                id: "ch-default".into(),
                label: "default".into(),
                is_own: true,
                is_hardcore: false,
                rom_file_id: Some(101),
                current: Some(R55Snap {
                    id: 10,
                    parent_id: None,
                    save_id: 2,
                    created: NOW - 720,
                    device_id: Some("dev-chrome".into()),
                    device_name: Some("Chrome on Android".into()),
                    shape: "SINGLE",
                    format: "native",
                    is_hardcore: false,
                    states: BTreeMap::new(),
                }),
            },
            R55Channel {
                id: "ch-custom".into(),
                label: "challenge".into(),
                is_own: true,
                is_hardcore: false,
                rom_file_id: Some(101),
                current: Some(R55Snap {
                    id: 11,
                    parent_id: None,
                    save_id: 3,
                    created: NOW + 50,
                    device_id: Some("dev-chrome".into()),
                    device_name: Some("Chrome on Android".into()),
                    shape: "SINGLE",
                    format: "native",
                    is_hardcore: false,
                    states: BTreeMap::new(),
                }),
            },
        ],
        vec![R55File { id: 101, file_name: "Golden Sun.gba".into(), size: 1024, md5: None }],
        Some(101),
    );
    let open = Gate::default();

    // 1. Pocket A downloads Chrome on Android's snapshot from the `default` channel (NOT the 10 h old autosave or custom channel).
    let a = Pocket::new("dev-a");
    let ctx_a = Ctx { net: &server, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &a.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx_a, ROM, &a.place), Outcome::Fetched { from: Some("Chrome on Android".into()) });
    assert_eq!(a.save().as_deref(), Some(&b"chrome-android-12m"[..]));

    // 2. Pocket A plays further and pushes natively via `POST /api/snapshots` -> becomes the NEW `default · Current` snapshot.
    a.play(b"rg40xxv-new-progress", NOW + 1_000);
    assert_eq!(sync_game(&ctx_a, ROM, &a.place), Outcome::Sent);
    assert_eq!(server.snapshot_uploads.load(Ordering::Relaxed), 1, "channel upload must use native POST /api/snapshots");
    assert_eq!(server.legacy_uploads.load(Ordering::Relaxed), 0, "confirmed channel must never use legacy POST /api/saves");
    let current = server.channel("ch-default").unwrap().current.expect("default channel still has current");
    assert_eq!(current.device_id.as_deref(), Some("dev-a"), "pocket-ui push became default channel's Current snapshot");
    assert_eq!(server.current_bytes("ch-default").as_deref(), Some(&b"rg40xxv-new-progress"[..]));

    // 3. Another client (Pocket B) immediately gets Pocket A's new Current snapshot with RG40XX V attribution.
    let b = Pocket::new("dev-b");
    let ctx_b = Ctx { net: &server, server: "http://romm", token: "tok", device_id: Some("dev-b"), data_dir: &b.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx_b, ROM, &b.place), Outcome::Fetched { from: Some("RG40XX V".into()) });
    assert_eq!(b.save().as_deref(), Some(&b"rg40xxv-new-progress"[..]));

    // 4. Neutral or multi-file container snapshots must never be blindly installed as raw .srm bytes.
    server.channels.lock().unwrap()[0].current.as_mut().unwrap().format = "neutral";
    let c = Pocket::new("dev-c");
    let ctx_c = Ctx { net: &server, server: "http://romm", token: "tok", device_id: Some("dev-c"), data_dir: &c.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert!(matches!(sync_game(&ctx_c, ROM, &c.place), Outcome::Failed(_)));
    assert_eq!(c.save(), None);
}

#[test]
fn romm_552_failed_or_invalid_channel_lookup_and_unusable_current_never_overwrite_active_save() {
    let open = Gate::default();
    let server = Romm55Server::new(
        vec![
            // Historical legacy slot save A.
            R55Row { id: 1, slot: Some("autosave".into()), channel_id: Some("ch-default".into()), emulator: Some("pocket-ui".into()), core: None, bytes: b"historical-A".to_vec(), updated: NOW - 7_200, device: Some("dev-a".into()), labels: Vec::new(), missing: false },
            // Active confirmed current save B.
            R55Row { id: 2, slot: None, channel_id: Some("ch-default".into()), emulator: Some("gambatte".into()), core: Some("gambatte".into()), bytes: b"confirmed-current-B".to_vec(), updated: NOW - 600, device: Some("dev-chrome".into()), labels: Vec::new(), missing: false },
            // Newer unslotted branch C in the same channel (e.g. from a conflicted branch push).
            R55Row { id: 3, slot: None, channel_id: Some("ch-default".into()), emulator: Some("gambatte".into()), core: Some("gambatte".into()), bytes: b"branch-C".to_vec(), updated: NOW + 300, device: Some("dev-chrome".into()), labels: Vec::new(), missing: false },
            // Even newer legacy row L kept out of the channel by RomM's bridge.
            R55Row { id: 4, slot: Some("default".into()), channel_id: Some("ch-default".into()), emulator: Some("retroarch".into()), core: None, bytes: b"newer-legacy-L".to_vec(), updated: NOW + 600, device: Some("dev-b".into()), labels: Vec::new(), missing: false },
        ],
        vec![R55Channel {
            id: "ch-default".into(),
            label: "default".into(),
            is_own: true,
            is_hardcore: false,
            rom_file_id: Some(101),
            current: Some(R55Snap {
                id: 10,
                parent_id: None,
                save_id: 2,
                created: NOW - 600,
                device_id: Some("dev-chrome".into()),
                device_name: Some("Chrome on Android".into()),
                shape: "SINGLE",
                format: "native",
                is_hardcore: false,
                states: BTreeMap::new(),
            }),
        }],
        vec![R55File { id: 101, file_name: "Golden Sun.gba".into(), size: 1024, md5: None }],
        Some(101),
    );

    // Pocket A agrees on confirmed current B first.
    let a = Pocket::new("dev-a");
    let ctx_a = Ctx { net: &server, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &a.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx_a, ROM, &a.place), Outcome::Fetched { from: Some("Chrome on Android".into()) });
    assert_eq!(a.save().as_deref(), Some(&b"confirmed-current-B"[..]));

    // 1. Confirmed current B must NOT be displaced by newer branch C or newer legacy row L.
    assert_eq!(sync_game(&ctx_a, ROM, &a.place), Outcome::Same);
    assert_eq!(a.save().as_deref(), Some(&b"confirmed-current-B"[..]));

    // 2. Timeout (status 0) or 503 on GET /api/roms/{id}: must end in Waiting and keep B active (never install branch C or legacy L).
    *server.detail_override.lock().unwrap() = R55DetailOverride::Status(0, Vec::new());
    assert_eq!(sync_game(&ctx_a, ROM, &a.place), Outcome::Waiting(Failure::Unreachable));
    assert_eq!(a.save().as_deref(), Some(&b"confirmed-current-B"[..]));

    *server.detail_override.lock().unwrap() = R55DetailOverride::Status(503, b"busy".to_vec());
    assert_eq!(sync_game(&ctx_a, ROM, &a.place), Outcome::Waiting(Failure::Server(503)));
    assert_eq!(a.save().as_deref(), Some(&b"confirmed-current-B"[..]));

    // 3. Invalid or contradictory GET /api/roms/{id} bodies: must end in Waiting and keep B active.
    for bad_body in [
        b"{not json".to_vec(),
        // Corrupt channel row (missing `id` / non-bool `is_own`) must NOT be silently dropped via filter_map.
        br#"{"id":7,"channel_file_id":101,"user_channels":[{"label":"default","is_own":"yes"}]}"#.to_vec(),
        // Contradictory current_snapshot_id with null current.
        br#"{"id":7,"channel_file_id":101,"user_channels":[{"id":"ch-default","label":"default","is_own":true,"rom_file_id":101,"current_snapshot_id":10,"current":null}]}"#.to_vec(),
        // Legacy-shaped 200 without `user_channels` while `/api/saves` contains channel_ids.
        br#"{"id":7,"fs_name":"Golden Sun.gba"}"#.to_vec(),
    ] {
        *server.detail_override.lock().unwrap() = R55DetailOverride::Raw200(bad_body);
        assert_eq!(sync_game(&ctx_a, ROM, &a.place), Outcome::Waiting(Failure::NotRomm));
        assert_eq!(a.save().as_deref(), Some(&b"confirmed-current-B"[..]));
    }
    *server.detail_override.lock().unwrap() = R55DetailOverride::Normal;

    // 4. Unusable confirmed current (missing_from_fs, 0-byte, neutral) must be reported as Failed, NEVER falling back to A/C/L.
    server.rows.lock().unwrap().iter_mut().find(|r| r.id == 2).unwrap().missing = true;
    assert!(matches!(sync_game(&ctx_a, ROM, &a.place), Outcome::Failed(_)));
    assert_eq!(a.save().as_deref(), Some(&b"confirmed-current-B"[..]));
    server.rows.lock().unwrap().iter_mut().find(|r| r.id == 2).unwrap().missing = false;

    let saved_b = server.rows.lock().unwrap().iter().find(|r| r.id == 2).unwrap().bytes.clone();
    server.rows.lock().unwrap().iter_mut().find(|r| r.id == 2).unwrap().bytes.clear();
    assert!(matches!(sync_game(&ctx_a, ROM, &a.place), Outcome::Failed(_)));
    assert_eq!(a.save().as_deref(), Some(&b"confirmed-current-B"[..]));
    server.rows.lock().unwrap().iter_mut().find(|r| r.id == 2).unwrap().bytes = saved_b;

    server.channels.lock().unwrap()[0].current.as_mut().unwrap().format = "neutral";
    assert!(matches!(sync_game(&ctx_a, ROM, &a.place), Outcome::Failed(_)));
    assert_eq!(a.save().as_deref(), Some(&b"confirmed-current-B"[..]));
    server.channels.lock().unwrap()[0].current.as_mut().unwrap().format = "native";

    // 5. Post-upload verification checks the exact channel UUID's `current`, NOT a newer legacy row with matching MD5.
    server.freeze_current_with_legacy_decoy.store(true, Ordering::Relaxed);
    a.play(b"local-B2", NOW + 1_000);
    assert_eq!(sync_game(&ctx_a, ROM, &a.place), Outcome::Failed(NOT_ON_TOP.into()));
    server.freeze_current_with_legacy_decoy.store(false, Ordering::Relaxed);
    // Restore local save to B to test counter-cases below.
    a.play(b"confirmed-current-B", NOW - 600);
    assert_eq!(sync_game(&ctx_a, ROM, &a.place), Outcome::Same);

    // 6. Empty `/api/saves?rom_id=7` on a 5.5 server STILL queries `GET /api/roms/7` and finds the confirmed channel current.
    server.hide_saves_list.store(true, Ordering::Relaxed);
    let fresh = Pocket::new("dev-b");
    let ctx_fresh = Ctx { net: &server, server: "http://romm", token: "tok", device_id: Some("dev-b"), data_dir: &fresh.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx_fresh, ROM, &fresh.place), Outcome::Fetched { from: Some("Chrome on Android".into()) });
    assert_eq!(fresh.save().as_deref(), Some(&b"confirmed-current-B"[..]));
    server.hide_saves_list.store(false, Ordering::Relaxed);

    // 7. Counter-case: valid confirmed current advances to D -> Pocket A fetches D cleanly.
    server.browser_push(R55SneakBrowserPush {
        channel_id: "ch-default".into(),
        bytes: b"confirmed-current-D".to_vec(),
        created: NOW + 2_000,
        states: BTreeMap::new(),
        make_hardcore: false,
    });
    assert_eq!(sync_game(&ctx_a, ROM, &a.place), Outcome::Fetched { from: Some("Chrome on Android".into()) });
    assert_eq!(a.save().as_deref(), Some(&b"confirmed-current-D"[..]));

    // 8. Counter-case: confirmed legacy server (200 without `user_channels`) with an unslotted manual backup.
    struct LegacyWithDetail<'a>(&'a Romm);
    impl Net for LegacyWithDetail<'_> {
        fn call(&self, m: &str, u: &str, t: Option<&str>, j: Option<&str>) -> Answer {
            if m == "GET" && u.ends_with(&format!("/api/roms/{ROM}")) {
                return Answer { status: 200, body: br#"{"id":7,"fs_name":"Golden Sun.gba"}"#.to_vec() };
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
    let legacy_romm = Romm::default();
    legacy_romm.add(ROM, b"legacy-autosave-1", Some("dev-b"));
    let legacy_net = LegacyWithDetail(&legacy_romm);
    let lp = Pocket::new("dev-a");
    let ctx_l = Ctx { net: &legacy_net, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &lp.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx_l, ROM, &lp.place), Outcome::Fetched { from: Some("TrimUI Brick".into()) });
    assert_eq!(lp.save().as_deref(), Some(&b"legacy-autosave-1"[..]), "unslotted manual backup in Romm is ignored");
    lp.play(b"legacy-autosave-2", NOW + 3_000);
    assert_eq!(sync_game(&ctx_l, ROM, &lp.place), Outcome::Sent);
    assert_eq!(legacy_romm.newest(ROM).unwrap().bytes, b"legacy-autosave-2");
}

#[test]
fn romm_552_multiple_default_channels_bind_read_write_and_base_to_same_file_and_uuid() {
    let open = Gate::default();
    let disc1_bytes = b"disc1-primary-save";
    let disc2_bytes = b"disc2-other-variant-save";
    assert_ne!(crate::md5::hex(disc1_bytes), crate::md5::hex(disc2_bytes));

    // RomM sorts `user_channels` by `updated_at DESC`: Disc 2 was touched most recently so it comes FIRST,
    // while `channel_file_id` points to Disc 1 (`101`).
    let server = Romm55Server::new(
        vec![
            R55Row { id: 1, slot: None, channel_id: Some("ch-disc1".into()), emulator: Some("pcsx".into()), core: None, bytes: disc1_bytes.to_vec(), updated: NOW - 1_000, device: Some("dev-chrome".into()), labels: Vec::new(), missing: false },
            R55Row { id: 2, slot: None, channel_id: Some("ch-disc2".into()), emulator: Some("pcsx".into()), core: None, bytes: disc2_bytes.to_vec(), updated: NOW - 100, device: Some("dev-chrome".into()), labels: Vec::new(), missing: false },
        ],
        vec![
            R55Channel {
                id: "ch-disc2".into(),
                label: "default".into(),
                is_own: true,
                is_hardcore: false,
                rom_file_id: Some(202),
                current: Some(R55Snap {
                    id: 20,
                    parent_id: None,
                    save_id: 2,
                    created: NOW - 100,
                    device_id: Some("dev-chrome".into()),
                    device_name: Some("Chrome on Android".into()),
                    shape: "SINGLE",
                    format: "native",
                    is_hardcore: false,
                    states: BTreeMap::new(),
                }),
            },
            R55Channel {
                id: "ch-disc1".into(),
                label: "default".into(),
                is_own: true,
                is_hardcore: false,
                rom_file_id: Some(101),
                current: Some(R55Snap {
                    id: 10,
                    parent_id: None,
                    save_id: 1,
                    created: NOW - 1_000,
                    device_id: Some("dev-chrome".into()),
                    device_name: Some("Chrome on Android".into()),
                    shape: "SINGLE",
                    format: "native",
                    is_hardcore: false,
                    states: BTreeMap::new(),
                }),
            },
        ],
        vec![
            R55File { id: 101, file_name: "Game (Disc 1).cue".into(), size: 120, md5: None },
            R55File { id: 202, file_name: "Game (Disc 2).cue".into(), size: 120, md5: None },
        ],
        Some(101),
    );

    // 1. Primary target (`channel_file_id = 101`) selects `ch-disc1` even though `ch-disc2` is listed first.
    let a = Pocket::new("dev-a");
    let ctx_a = Ctx { net: &server, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &a.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx_a, ROM, &a.place), Outcome::Fetched { from: Some("Chrome on Android".into()) });
    assert_eq!(a.save().as_deref(), Some(&disc1_bytes[..]), "must bind to channel_file_id=101, not first listed channel");
    let base_a = Book::load(&a.data).games[&ROM].clone();
    assert_eq!(base_a.channel_id.as_deref(), Some("ch-disc1"));
    assert_eq!(base_a.rom_file_id, Some(101));
    assert_eq!(base_a.snapshot_id, Some(10));

    // Reversing `user_channels` order still keeps Pocket A bound to `ch-disc1`.
    server.channels.lock().unwrap().reverse();
    assert_eq!(sync_game(&ctx_a, ROM, &a.place), Outcome::Same);
    server.channels.lock().unwrap().reverse();
    assert_eq!(sync_game(&ctx_a, ROM, &a.place), Outcome::Same);

    // Writing from Pocket A targets the EXACT same UUID `ch-disc1` and `rom_file_id: 101`, leaving `ch-disc2` untouched.
    a.play(b"disc1-pocket-v2", NOW + 500);
    assert_eq!(sync_game(&ctx_a, ROM, &a.place), Outcome::Sent);
    assert_eq!(server.current_bytes("ch-disc1").as_deref(), Some(&b"disc1-pocket-v2"[..]));
    assert_eq!(server.current_bytes("ch-disc2").as_deref(), Some(&disc2_bytes[..]), "ch-disc2 must stay untouched");
    let sent_manifest = server.last_manifest.lock().unwrap().clone().unwrap();
    assert_eq!(sent_manifest["channel_id"].as_str(), Some("ch-disc1"));
    assert_eq!(sent_manifest["rom_file_id"].as_u64(), Some(101));

    // 2. Launching Disc 2 explicitly (`RomFileHint` by file_name or file_id) binds read, write, and base to `ch-disc2`.
    let b = Pocket::new("dev-b");
    let ctx_b = Ctx { net: &server, server: "http://romm", token: "tok", device_id: Some("dev-b"), data_dir: &b.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    let hint_disc2 = RomFileHint { file_id: None, file_name: Some("Game (Disc 2).cue".into()), size: Some(120), md5: None };
    assert_eq!(sync_game_for(&ctx_b, ROM, Some(&hint_disc2), &b.place), Outcome::Fetched { from: Some("Chrome on Android".into()) });
    assert_eq!(b.save().as_deref(), Some(&disc2_bytes[..]));
    let base_b = Book::load(&b.data).games[&ROM].clone();
    assert_eq!(base_b.channel_id.as_deref(), Some("ch-disc2"));
    assert_eq!(base_b.rom_file_id, Some(202));
    b.play(b"disc2-pocket-v2", NOW + 600);
    assert_eq!(sync_game_for(&ctx_b, ROM, Some(&hint_disc2), &b.place), Outcome::Sent);
    assert_eq!(server.current_bytes("ch-disc2").as_deref(), Some(&b"disc2-pocket-v2"[..]));
    assert_eq!(server.current_bytes("ch-disc1").as_deref(), Some(&b"disc1-pocket-v2"[..]));

    // 3. Ambiguous target (two own `default` channels, no `channel_file_id`, no `RomFileHint`): must WAIT and NOT adopt/advance ROM-wide base.
    *server.channel_file_id.lock().unwrap() = None;
    let c = Pocket::new("dev-c");
    c.play(b"disc1-pocket-v2", NOW + 500);
    update_book(&c.data, |bk| {
        bk.games.insert(ROM, Base { md5: crate::md5::hex(b"disc1-pocket-v2"), id: 1, ..Base::default() });
    });
    let ctx_c = Ctx { net: &server, server: "http://romm", token: "tok", device_id: Some("dev-c"), data_dir: &c.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx_c, ROM, &c.place), Outcome::Waiting(Failure::NotRomm));
    let base_c_ambig = Book::load(&c.data).games[&ROM].clone();
    assert_eq!(base_c_ambig.channel_id, None, "ROM-wide base must NOT be bound while target is ambiguous");
    assert_eq!(base_c_ambig.rom_file_id, None);
    assert_eq!(c.save().as_deref(), Some(&b"disc1-pocket-v2"[..]));

    // 4. Once unambiguous (`channel_file_id = 101`), existing ROM-wide base IS adopted and bound to `ch-disc1` / `101`.
    *server.channel_file_id.lock().unwrap() = Some(101);
    assert_eq!(sync_game(&ctx_c, ROM, &c.place), Outcome::Same);
    let base_c_bound = Book::load(&c.data).games[&ROM].clone();
    assert_eq!(base_c_bound.channel_id.as_deref(), Some("ch-disc1"));
    assert_eq!(base_c_bound.rom_file_id, Some(101));

    // 5. Switching to Disc 2 later does NOT reuse `ch-disc1`'s base to clobber `ch-disc2` (first-meeting keeps both).
    c.play(b"newer-local-for-disc1", NOW + 50_000);
    assert_eq!(sync_game_for(&ctx_c, ROM, Some(&hint_disc2), &c.place), Outcome::KeptTheirs { from: Some("TrimUI Brick".into()) });
    assert_eq!(c.save().as_deref(), Some(&b"disc2-pocket-v2"[..]));
    assert!(c.kept().contains(&b"newer-local-for-disc1".to_vec()));
    assert_eq!(server.current_bytes("ch-disc2").as_deref(), Some(&b"disc2-pocket-v2"[..]), "ch-disc2 was never overwritten by ch-disc1's base");
}

#[test]
fn romm_552_concurrent_browser_push_during_upload_never_displaces_newer_current() {
    let open = Gate::default();
    let mut initial_states = BTreeMap::new();
    initial_states.insert("gambatte".to_string(), BTreeMap::from([("auto".to_string(), "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string())]));
    let server = Romm55Server::new(
        vec![R55Row {
            id: 1,
            slot: None,
            channel_id: Some("ch-default".into()),
            emulator: Some("gambatte".into()),
            core: Some("gambatte".into()),
            bytes: b"agreed-A".to_vec(),
            updated: NOW,
            device: Some("dev-chrome".into()),
            labels: Vec::new(),
            missing: false,
        }],
        vec![R55Channel {
            id: "ch-default".into(),
            label: "default".into(),
            is_own: true,
            is_hardcore: false,
            rom_file_id: Some(101),
            current: Some(R55Snap {
                id: 10,
                parent_id: None,
                save_id: 1,
                created: NOW,
                device_id: Some("dev-chrome".into()),
                device_name: Some("Chrome on Android".into()),
                shape: "SINGLE",
                format: "native",
                is_hardcore: false,
                states: initial_states,
            }),
        }],
        vec![R55File { id: 101, file_name: "Golden Sun.gba".into(), size: 1024, md5: None }],
        Some(101),
    );

    // Pocket A syncs agreed version A (snapshot 10).
    let a = Pocket::new("dev-a");
    let ctx_a = Ctx { net: &server, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &a.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx_a, ROM, &a.place), Outcome::Fetched { from: Some("Chrome on Android".into()) });
    assert_eq!(a.save().as_deref(), Some(&b"agreed-A"[..]));

    // Pocket A plays locally -> V (newer timestamp). Right between A's check and commit, the browser pushes B (snapshot 200)
    // carrying an updated state bank.
    a.play(b"pocket-V", NOW + 10_000);
    let mut browser_states = BTreeMap::new();
    browser_states.insert("gambatte".to_string(), BTreeMap::from([("auto".to_string(), "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_string())]));
    *server.sneak_push.lock().unwrap() = Some(R55SneakBrowserPush {
        channel_id: "ch-default".into(),
        bytes: b"browser-B".to_vec(),
        created: NOW + 5_000,
        states: browser_states.clone(),
        make_hardcore: false,
    });

    // 1. Sync #1: MUST send native `POST /api/snapshots` with `expected_current_id: 10`, hit HTTP 409, leave B as Current,
    //    keep local save V waiting, and NEVER report Sent/KeptOurs.
    let o1 = sync_game(&ctx_a, ROM, &a.place);
    assert_eq!(o1, Outcome::Waiting(Failure::Server(409)), "race A->B must conflict with 409 and stay waiting");
    assert_eq!(server.legacy_uploads.load(Ordering::Relaxed), 0, "must never use legacy bridge upload for confirmed 5.5 channel");
    assert_eq!(server.snapshot_uploads.load(Ordering::Relaxed), 1);
    assert_eq!(server.current_bytes("ch-default").as_deref(), Some(&b"browser-B"[..]), "browser save B must remain channel Current");
    let m1 = server.last_manifest.lock().unwrap().clone().unwrap();
    assert_eq!(m1["expected_current_id"].as_u64(), Some(10));
    assert_eq!(m1["parent_snapshot_id"].as_u64(), Some(10));
    assert_eq!(a.save().as_deref(), Some(&b"pocket-V"[..]), "local save stays intact");
    assert_eq!(Book::load(&a.data).waiting(), vec![ROM], "local save stays marked waiting");
    assert_eq!(Book::load(&a.data).games[&ROM].md5, crate::md5::hex(b"agreed-A"), "base stays at A until compared with B");

    // 2. Sync #2: re-reads actual Current B (snapshot 200), compares via Step::Apart, keeps B locally, and pushes V
    //    with `expected_current_id: 200` and `parent_snapshot_id: 200` so B's state bank is carried forward intact.
    let b_snap_id = server.channel("ch-default").unwrap().current.unwrap().id;
    let o2 = sync_game(&ctx_a, ROM, &a.place);
    assert_eq!(o2, Outcome::KeptOurs);
    assert!(a.kept().contains(&b"browser-B".to_vec()), "browser save B kept locally before ours became current");
    assert!(a.kept().contains(&b"agreed-A".to_vec()));
    let cur_after = server.channel("ch-default").unwrap().current.unwrap();
    assert_eq!(server.current_bytes("ch-default").as_deref(), Some(&b"pocket-V"[..]));
    assert_eq!(cur_after.parent_id, Some(b_snap_id), "new snapshot builds on B as parent");
    assert_eq!(cur_after.states, browser_states, "existing state bank from B must be preserved");
    let m2 = server.last_manifest.lock().unwrap().clone().unwrap();
    assert_eq!(m2["expected_current_id"].as_u64(), Some(b_snap_id));
    assert_eq!(m2["parent_snapshot_id"].as_u64(), Some(b_snap_id));
    assert_eq!(m2["is_hardcore"].as_bool(), Some(false));
    assert_eq!(m2["approve_hardcore_downgrade"].as_bool(), Some(false));

    // 3. Hardcore protection: both pre-known `is_hardcore: true` and racing 409 `hardcore_downgrade` refuse downgrade.
    server.channels.lock().unwrap()[0].is_hardcore = true;
    a.play(b"softcore-attempt-1", NOW + 20_000);
    let uploads_before_hc = server.snapshot_uploads.load(Ordering::Relaxed);
    assert!(matches!(sync_game(&ctx_a, ROM, &a.place), Outcome::Failed(_)));
    assert_eq!(server.snapshot_uploads.load(Ordering::Relaxed), uploads_before_hc, "known hardcore channel is not downgraded");
    assert_eq!(server.current_bytes("ch-default").as_deref(), Some(&b"pocket-V"[..]));
    assert_eq!(Book::load(&a.data).waiting(), vec![ROM]);

    // Racing hardcore switch: read sees `is_hardcore: false`, then server flips hardcore right before commit -> 409 `hardcore_downgrade`.
    server.channels.lock().unwrap()[0].is_hardcore = false;
    *server.sneak_push.lock().unwrap() = None;
    struct FlipHardcoreOnPush<'a>(&'a Romm55Server);
    impl Net for FlipHardcoreOnPush<'_> {
        fn call(&self, m: &str, u: &str, t: Option<&str>, j: Option<&str>) -> Answer {
            self.0.call(m, u, t, j)
        }
        fn fetch(&self, u: &str, t: &str, p: &Path, s: u64, st: &AtomicBool, pr: &(dyn Fn(u64) + Sync)) -> Fetched {
            self.0.fetch(u, t, p, s, st, pr)
        }
        fn upload_with_fields(&self, u: &str, t: &str, fields: &[(&str, &str)], field: &str, n: &str, file: &Path) -> Answer {
            self.0.channels.lock().unwrap()[0].is_hardcore = true;
            self.0.upload_with_fields(u, t, fields, field, n, file)
        }
    }
    let hc_net = FlipHardcoreOnPush(&server);
    let ctx_hc = Ctx { net: &hc_net, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &a.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert!(matches!(sync_game(&ctx_hc, ROM, &a.place), Outcome::Failed(_)));
    assert_eq!(server.current_bytes("ch-default").as_deref(), Some(&b"pocket-V"[..]), "hardcore current untouched on 409 hardcore_downgrade");
    assert_eq!(Book::load(&a.data).waiting(), vec![ROM]);
}

#[test]
fn romm_552_empty_channel_and_legacy_rows_upload_via_native_snapshots_never_legacy_saves() {
    let open = Gate::default();

    // 1. Confirmed RomM 5.5+ server with an EMPTY `default` channel (`current: null`) alongside an older legacy
    //    `autosave` row: Pocket reads the legacy row, and when uploading MUST use native `POST /api/snapshots`
    //    (never `POST /api/saves`) so a concurrent browser push cannot be overwritten by RomM's legacy bridge.
    let server_empty = Romm55Server::new(
        vec![R55Row {
            id: 1,
            slot: Some("autosave".into()),
            channel_id: Some("ch-empty".into()),
            emulator: Some("pocket-ui".into()),
            core: None,
            bytes: b"legacy-pre-55".to_vec(),
            updated: NOW - 3_600,
            device: Some("dev-b".into()),
            labels: Vec::new(),
            missing: false,
        }],
        vec![R55Channel {
            id: "ch-empty".into(),
            label: "default".into(),
            is_own: true,
            is_hardcore: false,
            rom_file_id: Some(101),
            current: None,
        }],
        vec![R55File { id: 101, file_name: "Golden Sun.gba".into(), size: 1024, md5: None }],
        Some(101),
    );
    let a = Pocket::new("dev-a");
    let ctx_a = Ctx { net: &server_empty, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &a.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx_a, ROM, &a.place), Outcome::Fetched { from: Some("TrimUI Brick".into()) });
    assert_eq!(a.save().as_deref(), Some(&b"legacy-pre-55"[..]));

    // Race: browser pushes its first snapshot into `ch-empty` right before Pocket A's upload commits.
    // Because Pocket A uses native `POST /api/snapshots` with `expected_current_id: null`, RomM refuses with 409
    // instead of letting the legacy bridge overwrite the browser's new current!
    a.play(b"pocket-after-legacy", NOW + 1_000);
    *server_empty.sneak_push.lock().unwrap() = Some(R55SneakBrowserPush {
        channel_id: "ch-empty".into(),
        bytes: b"browser-first-snap".to_vec(),
        created: NOW + 500,
        states: BTreeMap::new(),
        make_hardcore: false,
    });
    assert_eq!(sync_game(&ctx_a, ROM, &a.place), Outcome::Waiting(Failure::Server(409)));
    assert_eq!(server_empty.legacy_uploads.load(Ordering::Relaxed), 0, "confirmed 5.5 server must NEVER use legacy POST /api/saves");
    assert_eq!(server_empty.snapshot_uploads.load(Ordering::Relaxed), 1, "must upload natively via POST /api/snapshots");
    assert_eq!(server_empty.current_bytes("ch-empty").as_deref(), Some(&b"browser-first-snap"[..]), "browser current stays untouched");
    let m1 = server_empty.last_manifest.lock().unwrap().clone().unwrap();
    assert_eq!(m1["channel_id"].as_str(), Some("ch-empty"));
    assert!(m1["expected_current_id"].is_null());
    assert!(m1["parent_snapshot_id"].is_null());

    // Without a race on an empty channel + legacy row, native `POST /api/snapshots` promotes our save cleanly to Current.
    let server_uncreated = Romm55Server::new(
        vec![R55Row {
            id: 1,
            slot: Some("autosave".into()),
            channel_id: None,
            emulator: Some("pocket-ui".into()),
            core: None,
            bytes: b"legacy-unlinked".to_vec(),
            updated: NOW - 3_600,
            device: Some("dev-b".into()),
            labels: Vec::new(),
            missing: false,
        }],
        Vec::new(),
        vec![R55File { id: 101, file_name: "Golden Sun.gba".into(), size: 1024, md5: None }],
        Some(101),
    );
    let b = Pocket::new("dev-b");
    let ctx_b = Ctx { net: &server_uncreated, server: "http://romm", token: "tok", device_id: Some("dev-b"), data_dir: &b.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx_b, ROM, &b.place), Outcome::Fetched { from: None });
    assert_eq!(b.save().as_deref(), Some(&b"legacy-unlinked"[..]));
    b.play(b"pocket-first-snapshot", NOW + 1_000);
    assert_eq!(sync_game(&ctx_b, ROM, &b.place), Outcome::Sent);
    assert_eq!(server_uncreated.legacy_uploads.load(Ordering::Relaxed), 0, "confirmed 5.5 empty user_channels must NEVER fall back to POST /api/saves");
    assert_eq!(server_uncreated.snapshot_uploads.load(Ordering::Relaxed), 1);
    let expected_cid = deterministic_default_channel_id(42, ROM, Some(101), false);
    assert_eq!(server_uncreated.current_bytes(&expected_cid).as_deref(), Some(&b"pocket-first-snapshot"[..]));
}

#[test]
fn romm_detail_404_empty_or_body_waits_and_never_falls_back_to_legacy() {
    let open = Gate::default();
    let legacy_romm = Romm::default();
    legacy_romm.add(ROM, b"server-legacy-save", Some("dev-b"));

    struct DetailOverrideNet<'a> {
        inner: &'a Romm,
        status: u16,
        body: Vec<u8>,
    }
    impl Net for DetailOverrideNet<'_> {
        fn call(&self, m: &str, u: &str, t: Option<&str>, j: Option<&str>) -> Answer {
            if m == "GET" && u.ends_with(&format!("/api/roms/{ROM}")) {
                return Answer { status: self.status, body: self.body.clone() };
            }
            self.inner.call(m, u, t, j)
        }
        fn fetch(&self, u: &str, t: &str, p: &Path, s: u64, st: &AtomicBool, pr: &(dyn Fn(u64) + Sync)) -> Fetched {
            self.inner.fetch(u, t, p, s, st, pr)
        }
        fn upload(&self, u: &str, t: &str, f: &str, n: &str, file: &Path) -> Answer {
            self.inner.upload(u, t, f, n, file)
        }
    }

    // 1. Empty-body HTTP 404 on GET /api/roms/{id} (e.g. reverse proxy, missing permission, deleted ROM) MUST NOT be
    //    mistaken for a legacy server: must end in Waiting(Gone), never fetch or upload.
    for (label, status, body, want_failure) in [
        ("empty 404", 404, Vec::new(), Failure::Gone),
        ("json 404", 404, br#"{"detail":"ROM not found"}"#.to_vec(), Failure::Gone),
        ("200 missing id", 200, b"{}".to_vec(), Failure::NotRomm),
        ("200 wrong id", 200, br#"{"id":999}"#.to_vec(), Failure::NotRomm),
    ] {
        let p = Pocket::new("dev-a");
        p.play(b"local-unsynced", NOW + 500);
        let uploads_before = legacy_romm.uploads.load(Ordering::Relaxed);
        let net = DetailOverrideNet { inner: &legacy_romm, status, body };
        let ctx = Ctx { net: &net, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &p.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
        assert_eq!(sync_game(&ctx, ROM, &p.place), Outcome::Waiting(want_failure), "{label} must wait, never fall back to legacy");
        assert_eq!(p.save().as_deref(), Some(&b"local-unsynced"[..]), "{label}: local save stays untouched");
        assert_eq!(legacy_romm.uploads.load(Ordering::Relaxed), uploads_before, "{label}: no legacy upload sent");
    }

    // 2. Counter-case: valid HTTP 200 JSON with matching `id` and no `user_channels` confirms legacy server.
    let ok_net = DetailOverrideNet { inner: &legacy_romm, status: 200, body: br#"{"id":7,"fs_name":"Golden Sun.gba"}"#.to_vec() };
    let p_ok = Pocket::new("dev-a");
    let ctx_ok = Ctx { net: &ok_net, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &p_ok.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx_ok, ROM, &p_ok.place), Outcome::Fetched { from: Some("TrimUI Brick".into()) });
    assert_eq!(p_ok.save().as_deref(), Some(&b"server-legacy-save"[..]));
}

#[test]
fn romm_552_parallel_first_uploads_share_deterministic_channel_id_and_never_deadlock() {
    let open = Gate::default();

    // 1. Deterministic UUIDv8 format & multi-user / multi-file isolation.
    let u1_f101 = deterministic_default_channel_id(1, ROM, Some(101), false);
    let u2_f101 = deterministic_default_channel_id(2, ROM, Some(101), false);
    let u1_f202 = deterministic_default_channel_id(1, ROM, Some(202), false);
    let u1_phys = deterministic_default_channel_id(1, ROM, None, true);
    assert_eq!(u1_f101.len(), 36);
    assert_eq!(&u1_f101[14..15], "8", "RFC 9562 UUIDv8 version nibble: {u1_f101}");
    assert!(matches!(&u1_f101[19..20], "8" | "9" | "a" | "b"), "RFC 4122/9562 variant nibble: {u1_f101}");
    assert_eq!(u1_f101, deterministic_default_channel_id(1, ROM, Some(101), false));
    assert_ne!(u1_f101, u2_f101, "different users on same RomM server must never share a channel UUID");
    assert_ne!(u1_f101, u1_f202, "different ROM files must never share a channel UUID");
    assert_ne!(u1_f101, u1_phys, "physical game UUID must differ from file-backed UUID");

    // 2. Parallel first uploads from two Pocket clients (same user, fresh RomM 5.5 game with `user_channels: []`):
    //    Pocket A wins and creates deterministic channel U; Pocket B arrives right after with the EXACT SAME U +
    //    `label: "default"` + `expected_current_id: null` -> RomM locks U, returns HTTP 409, NEVER creates a second
    //    `default` channel, and Pocket B reconciles cleanly on its next sync.
    let server_same = Romm55Server::new(
        Vec::new(),
        Vec::new(),
        vec![R55File { id: 101, file_name: "Golden Sun.gba".into(), size: 1024, md5: None }],
        Some(101),
    );
    *server_same.me_user_id.lock().unwrap() = Some(42);
    let det_cid = deterministic_default_channel_id(42, ROM, Some(101), false);

    // Pocket B reads empty `user_channels`, while Pocket A commits `det_cid` right before Pocket B's POST arrives.
    let b = Pocket::new("dev-b");
    b.play(b"pocket-b-first", NOW + 2_000);
    *server_same.sneak_create_channel.lock().unwrap() = Some(R55SneakCreateChannel {
        channel_id: det_cid.clone(),
        label: "default".into(),
        rom_file_id: Some(101),
        created_at: iso(NOW + 1_000),
        bytes: b"pocket-a-first".to_vec(),
        device_id: Some("dev-a".into()),
        device_name: Some("pocket-ui (RG40XX V)".into()),
    });
    let ctx_b = Ctx { net: &server_same, server: "http://romm", token: "tok", device_id: Some("dev-b"), data_dir: &b.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx_b, ROM, &b.place), Outcome::Waiting(Failure::Server(409)));
    assert_eq!(server_same.users_me_calls.load(Ordering::Relaxed), 1, "fetched /api/users/me once because rom_user.user_id was -1");
    let m_b = server_same.last_manifest.lock().unwrap().clone().unwrap();
    assert_eq!(m_b["channel_id"].as_str(), Some(det_cid.as_str()), "first push sends deterministic channel_id");
    assert_eq!(m_b["label"].as_str(), Some("default"), "first push also sends label=default");
    assert!(m_b["expected_current_id"].is_null());
    assert_eq!(server_same.channels.lock().unwrap().len(), 1, "ONLY ONE default channel was created");
    assert_eq!(server_same.current_bytes(&det_cid).as_deref(), Some(&b"pocket-a-first"[..]), "Pocket A's save stays Current");
    assert_eq!(b.save().as_deref(), Some(&b"pocket-b-first"[..]), "Pocket B's local save stays intact");
    assert_eq!(Book::load(&b.data).waiting(), vec![ROM]);

    // Pocket B's next sync sees the single channel, reconciles (first meeting keeps B's locally and takes A's), no deadlock.
    assert_eq!(sync_game(&ctx_b, ROM, &b.place), Outcome::KeptTheirs { from: Some("RG40XX V".into()) });
    assert_eq!(b.save().as_deref(), Some(&b"pocket-a-first"[..]));
    assert!(b.kept().contains(&b"pocket-b-first".to_vec()));
    assert_eq!(Book::load(&b.data).games[&ROM].channel_id.as_deref(), Some(det_cid.as_str()));

    // 3. Renamed deterministic channel safety: if the user renamed `det_cid` to `"speedrun"`, a new `default` push
    //    omits `det_cid` so `"speedrun"` is never touched.
    let server_renamed = Romm55Server::new(
        vec![R55Row {
            id: 1,
            slot: None,
            channel_id: Some(det_cid.clone()),
            emulator: Some("pocket-ui".into()),
            core: None,
            bytes: b"speedrun-save".to_vec(),
            updated: NOW,
            device: Some("dev-a".into()),
            labels: Vec::new(),
            missing: false,
        }],
        vec![R55Channel {
            id: det_cid.clone(),
            label: "speedrun".into(),
            is_own: true,
            is_hardcore: false,
            rom_file_id: Some(101),
            current: Some(R55Snap {
                id: 10,
                parent_id: None,
                save_id: 1,
                created: NOW,
                device_id: Some("dev-a".into()),
                device_name: Some("pocket-ui (RG40XX V)".into()),
                shape: "SINGLE",
                format: "native",
                is_hardcore: false,
                states: BTreeMap::new(),
            }),
        }],
        vec![R55File { id: 101, file_name: "Golden Sun.gba".into(), size: 1024, md5: None }],
        Some(101),
    );
    *server_renamed.rom_user_id.lock().unwrap() = Some(42);
    let r = Pocket::new("dev-a");
    r.play(b"new-default-save", NOW + 1_000);
    let ctx_r = Ctx { net: &server_renamed, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &r.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx_r, ROM, &r.place), Outcome::Sent);
    assert_eq!(server_renamed.users_me_calls.load(Ordering::Relaxed), 0, "rom_user.user_id avoided /api/users/me call");
    assert_eq!(server_renamed.current_bytes(&det_cid).as_deref(), Some(&b"speedrun-save"[..]), "renamed speedrun channel stayed untouched");
    let m_r = server_renamed.last_manifest.lock().unwrap().clone().unwrap();
    assert!(m_r.get("channel_id").is_none(), "colliding deterministic UUID must be omitted when already used under another label");

    // 4. Parallel first upload against an external client (Web Player minting a random server UUID7):
    //    Web Player creates `ch-web-uuid7` (earlier `created_at`) right before Pocket A's push creates `det_cid`.
    //    Post-upload verification detects the sibling own `default` channel on file 101 -> MUST NOT claim Sent or
    //    advance Base, and subsequent syncs converge deterministically on the canonical channel (`ch-web-uuid7`)
    //    without ever deadlocking!
    let server_ext = Romm55Server::new(
        Vec::new(),
        Vec::new(),
        vec![R55File { id: 101, file_name: "Golden Sun.gba".into(), size: 1024, md5: None }],
        Some(101),
    );
    *server_ext.rom_user_id.lock().unwrap() = Some(42);
    let a_ext = Pocket::new("dev-a");
    a_ext.play(b"pocket-ext-first", NOW + 2_000);
    *server_ext.sneak_create_channel.lock().unwrap() = Some(R55SneakCreateChannel {
        channel_id: "01940000-0000-7000-8000-000000000001".into(),
        label: "default".into(),
        rom_file_id: Some(101),
        created_at: "2026-11-10T10:00:00.100000+00:00".into(),
        bytes: b"web-ext-first".to_vec(),
        device_id: Some("dev-chrome".into()),
        device_name: Some("Chrome on Android".into()),
    });
    // Ensure Pocket's newly created channel gets a slightly later created_at in the same second.
    server_ext
        .channel_created_at
        .lock()
        .unwrap()
        .insert(det_cid.clone(), "2026-11-10T10:00:00.250000+00:00".into());

    let ctx_ext_a = Ctx { net: &server_ext, server: "http://romm", token: "tok", device_id: Some("dev-a"), data_dir: &a_ext.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert_eq!(
        sync_game(&ctx_ext_a, ROM, &a_ext.place),
        Outcome::Waiting(Failure::Server(409)),
        "post-upload check must flag duplicate default channel instead of falsely reporting Sent",
    );
    assert!(Book::load(&a_ext.data).games[&ROM].md5.is_empty(), "base must NOT advance to the duplicate channel");
    assert_eq!(Book::load(&a_ext.data).waiting(), vec![ROM]);

    // Next sync on Pocket A (even with `user_channels` ordered newest-first): deterministically picks canonical
    // `ch-web-uuid7` (earliest created_at), reconciles cleanly without deadlocking, and binds Base to `ch-web-uuid7`.
    server_ext.channels.lock().unwrap().reverse();
    assert_eq!(
        sync_game(&ctx_ext_a, ROM, &a_ext.place),
        Outcome::KeptTheirs { from: Some("Chrome on Android".into()) },
        "next sync must converge on the canonical earliest default channel instead of deadlocking",
    );
    assert_eq!(a_ext.save().as_deref(), Some(&b"web-ext-first"[..]));
    assert!(a_ext.kept().contains(&b"pocket-ext-first".to_vec()), "Pocket A's save kept in local backups");
    assert_eq!(server_ext.current_bytes(&det_cid).as_deref(), Some(&b"pocket-ext-first"[..]), "and preserved on RomM");
    assert_eq!(Book::load(&a_ext.data).games[&ROM].channel_id.as_deref(), Some("01940000-0000-7000-8000-000000000001"));

    // Subsequent play on Pocket A uploads cleanly to canonical `ch-web-uuid7`, and Pocket B converges on the exact same channel.
    a_ext.play(b"pocket-ext-v2", NOW + 5_000);
    assert_eq!(sync_game(&ctx_ext_a, ROM, &a_ext.place), Outcome::Sent);
    assert_eq!(server_ext.current_bytes("01940000-0000-7000-8000-000000000001").as_deref(), Some(&b"pocket-ext-v2"[..]));

    let b_ext = Pocket::new("dev-b");
    let ctx_ext_b = Ctx { net: &server_ext, server: "http://romm", token: "tok", device_id: Some("dev-b"), data_dir: &b_ext.data, emulator: "pocket-ui", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx_ext_b, ROM, &b_ext.place), Outcome::Fetched { from: Some("RG40XX V".into()) });
    assert_eq!(b_ext.save().as_deref(), Some(&b"pocket-ext-v2"[..]));
}

/// RomM 5.5.2 pull & metadata fixes:
/// 1) A state-only `current` snapshot (`save: null`) is valid (not `Outcome::Failed`) and local battery saves upload
///    on top of it carrying its `parent_snapshot_id` and state bank forward.
/// 2) Non-game ROM attachments (`category: "doc" | "patch" | "soundtrack"`) never break `resolve_target_file_id`.
/// 3) A sole unlinked `default` channel (`rom_file_id: None`, e.g. after a server rescan) pulls cleanly on a
///    single-file ROM, while an exact `rom_file_id` channel still wins when both exist.
/// 4) Native snapshot uploads send both `emulator` and `core` when the active libretro core is known, and omit
///    `core` for the generic `"pocket-ui"` fallback.
#[test]
fn romm_552_state_only_snapshot_and_non_game_files_and_unlinked_default_channel() {
    let open = Gate::default();

    // 1. State-only snapshot (`save: null`) in default channel + `core` metadata on upload.
    let mut bank = BTreeMap::new();
    bank.insert("gpsp".into(), BTreeMap::from([("auto".into(), "statehash-gpsp-auto".into())]));
    let server_state_only = Romm55Server::new(
        Vec::new(),
        vec![R55Channel {
            id: "ch-state-only".into(),
            label: "default".into(),
            is_own: true,
            is_hardcore: false,
            rom_file_id: Some(101),
            current: Some(R55Snap {
                id: 200,
                parent_id: None,
                save_id: 0,
                created: NOW + 1_000,
                device_id: Some("dev-chrome".into()),
                device_name: Some("Chrome on Android".into()),
                shape: "SINGLE",
                format: "native",
                is_hardcore: false,
                states: bank.clone(),
            }),
        }],
        vec![R55File { id: 101, file_name: "Golden Sun.gba".into(), size: 1024, md5: None }],
        Some(101),
    );
    let brick = Pocket::new("dev-b");
    let ctx_brick = Ctx {
        net: &server_state_only,
        server: "http://romm",
        token: "tok",
        device_id: Some("dev-b"),
        data_dir: &brick.data,
        emulator: "gpsp",
        wanted: &|| true,
        gate: &open,
    };
    let r0 = sync_game_report(&ctx_brick, ROM, None, &brick.place);
    assert_eq!(r0.outcome, Outcome::Same, "state-only snapshot without local save must not fail");
    assert_eq!(r0.unsynced, UnsyncedSaves::None);

    // Local device now creates an in-game save: uploads cleanly on top of snapshot 200 carrying its state bank forward
    // and tagging both `emulator` and `core` as "gpsp".
    brick.play(b"brick-first-save", NOW + 2_000);
    let r1 = sync_game_report(&ctx_brick, ROM, None, &brick.place);
    assert_eq!(r1.outcome, Outcome::Sent);
    let manifest = server_state_only.last_manifest.lock().unwrap().clone().unwrap();
    assert_eq!(manifest["parent_snapshot_id"].as_u64(), Some(200));
    assert_eq!(manifest["expected_current_id"].as_u64(), Some(200));
    assert_eq!(manifest["emulator"].as_str(), Some("gpsp"));
    assert_eq!(manifest["core"].as_str(), Some("gpsp"));
    assert_eq!(server_state_only.channel("ch-state-only").unwrap().current.unwrap().states, bank);

    // Generic "pocket-ui" fallback omits `core`.
    let generic = Pocket::new("dev-a");
    let server_generic = Romm55Server::new(
        Vec::new(),
        Vec::new(),
        vec![R55File { id: 101, file_name: "Golden Sun.gba".into(), size: 1024, md5: None }],
        Some(101),
    );
    generic.play(b"generic-save", NOW + 2_000);
    let ctx_generic = Ctx {
        net: &server_generic,
        server: "http://romm",
        token: "tok",
        device_id: Some("dev-a"),
        data_dir: &generic.data,
        emulator: "pocket-ui",
        wanted: &|| true,
        gate: &open,
    };
    assert_eq!(sync_game(&ctx_generic, ROM, &generic.place), Outcome::Sent);
    let mg = server_generic.last_manifest.lock().unwrap().clone().unwrap();
    assert_eq!(mg["emulator"].as_str(), Some("pocket-ui"));
    assert!(mg.get("core").is_none(), "generic pocket-ui fallback must not send core");

    // 2. Non-game attachments (`doc`, `patch`, `soundtrack`) in `detail.files` must not confuse file matching.
    let server_attachments = Romm55Server::new(
        vec![R55Row {
            id: 50,
            slot: None,
            channel_id: Some("ch-att".into()),
            emulator: Some("mgba".into()),
            core: Some("mgba".into()),
            bytes: b"romm-save-with-attachments".to_vec(),
            updated: NOW + 1_500,
            device: Some("dev-chrome".into()),
            labels: Vec::new(),
            missing: false,
        }],
        vec![R55Channel {
            id: "ch-att".into(),
            label: "default".into(),
            is_own: true,
            is_hardcore: false,
            rom_file_id: Some(101),
            current: Some(R55Snap {
                id: 210,
                parent_id: None,
                save_id: 50,
                created: NOW + 1_500,
                device_id: Some("dev-chrome".into()),
                device_name: Some("Chrome on Android".into()),
                shape: "SINGLE",
                format: "native",
                is_hardcore: false,
                states: BTreeMap::new(),
            }),
        }],
        vec![
            R55File { id: 101, file_name: "Golden Sun.gba".into(), size: 1024, md5: None },
            R55File { id: 102, file_name: "Manual.pdf".into(), size: 2048, md5: None },
            R55File { id: 103, file_name: "Translation.ips".into(), size: 64, md5: None },
            R55File { id: 104, file_name: "OST.mp3".into(), size: 4096, md5: None },
        ],
        None,
    );
    {
        let mut cats = server_attachments.file_categories.lock().unwrap();
        cats.insert(101, "game".into());
        cats.insert(102, "doc".into());
        cats.insert(103, "patch".into());
        cats.insert(104, "soundtrack".into());
    }
    let att_dev = Pocket::new("dev-b");
    let ctx_att = Ctx {
        net: &server_attachments,
        server: "http://romm",
        token: "tok",
        device_id: Some("dev-b"),
        data_dir: &att_dev.data,
        emulator: "gpsp",
        wanted: &|| true,
        gate: &open,
    };
    let hint_other_case = RomFileHint { file_id: None, file_name: Some("golden sun.gba".into()), size: Some(1024), md5: None };
    assert_eq!(
        sync_game_for(&ctx_att, ROM, Some(&hint_other_case), &att_dev.place),
        Outcome::Fetched { from: Some("Chrome on Android".into()) },
        "attachments must not cause NotRomm or block pull",
    );
    assert_eq!(att_dev.save().as_deref(), Some(&b"romm-save-with-attachments"[..]));

    // 3. Sole unlinked `default` channel (`rom_file_id: None`) on a single-file ROM after rescan/rehash pulls cleanly.
    let server_unlinked = Romm55Server::new(
        vec![R55Row {
            id: 60,
            slot: None,
            channel_id: Some("ch-unlinked".into()),
            emulator: Some("mgba".into()),
            core: Some("mgba".into()),
            bytes: b"rescanned-rom-save".to_vec(),
            updated: NOW + 1_800,
            device: Some("dev-chrome".into()),
            labels: Vec::new(),
            missing: false,
        }],
        vec![R55Channel {
            id: "ch-unlinked".into(),
            label: "default".into(),
            is_own: true,
            is_hardcore: false,
            rom_file_id: None,
            current: Some(R55Snap {
                id: 220,
                parent_id: None,
                save_id: 60,
                created: NOW + 1_800,
                device_id: Some("dev-chrome".into()),
                device_name: Some("Chrome on Android".into()),
                shape: "SINGLE",
                format: "native",
                is_hardcore: false,
                states: BTreeMap::new(),
            }),
        }],
        vec![R55File { id: 202, file_name: "Golden Sun.gba".into(), size: 1024, md5: None }],
        Some(202),
    );
    let unl_dev = Pocket::new("dev-b");
    let ctx_unl = Ctx {
        net: &server_unlinked,
        server: "http://romm",
        token: "tok",
        device_id: Some("dev-b"),
        data_dir: &unl_dev.data,
        emulator: "gpsp",
        wanted: &|| true,
        gate: &open,
    };
    assert_eq!(
        sync_game(&ctx_unl, ROM, &unl_dev.place),
        Outcome::Fetched { from: Some("Chrome on Android".into()) },
        "sole unlinked default channel on a single-file ROM must pull cleanly",
    );
    assert_eq!(unl_dev.save().as_deref(), Some(&b"rescanned-rom-save"[..]));

    // Exact `rom_file_id` channel still takes priority over an orphaned `rom_file_id: None` channel.
    server_unlinked.rows.lock().unwrap().push(R55Row {
        id: 61,
        slot: None,
        channel_id: Some("ch-exact".into()),
        emulator: Some("gpsp".into()),
        core: Some("gpsp".into()),
        bytes: b"exact-channel-save".to_vec(),
        updated: NOW + 2_500,
        device: Some("dev-a".into()),
        labels: Vec::new(),
        missing: false,
    });
    server_unlinked.channels.lock().unwrap().push(R55Channel {
        id: "ch-exact".into(),
        label: "default".into(),
        is_own: true,
        is_hardcore: false,
        rom_file_id: Some(202),
        current: Some(R55Snap {
            id: 221,
            parent_id: None,
            save_id: 61,
            created: NOW + 2_500,
            device_id: Some("dev-a".into()),
            device_name: Some("RG40XX V".into()),
            shape: "SINGLE",
            format: "native",
            is_hardcore: false,
            states: BTreeMap::new(),
        }),
    });
    let exact_dev = Pocket::new("dev-b");
    let ctx_exact = Ctx {
        net: &server_unlinked,
        server: "http://romm",
        token: "tok",
        device_id: Some("dev-b"),
        data_dir: &exact_dev.data,
        emulator: "gpsp",
        wanted: &|| true,
        gate: &open,
    };
    assert_eq!(sync_game(&ctx_exact, ROM, &exact_dev.place), Outcome::Fetched { from: Some("RG40XX V".into()) });
    assert_eq!(exact_dev.save().as_deref(), Some(&b"exact-channel-save"[..]));
}

/// When RomM holds saves outside the `default` sync channel (e.g. a custom channel or unslotted legacy upload) or a
/// newer legacy `autosave` row held out of `channel.current` by RomM 5.5.2's bridge, `sync_game_report` surfaces
/// `UnsyncedSaves` honestly without overwriting active saves so manual sync never claims "Up to date".
#[test]
fn romm_552_unsynced_saves_reported_honestly_without_overwriting() {
    let open = Gate::default();

    // 1. Custom channel save only (`speedrun`), nothing in `default`.
    let server_custom = Romm55Server::new(
        vec![R55Row {
            id: 70,
            slot: Some("speedrun".into()),
            channel_id: Some("ch-speedrun".into()),
            emulator: Some("mgba".into()),
            core: Some("mgba".into()),
            bytes: b"speedrun-progress".to_vec(),
            updated: NOW + 1_000,
            device: Some("dev-chrome".into()),
            labels: Vec::new(),
            missing: false,
        }],
        vec![R55Channel {
            id: "ch-speedrun".into(),
            label: "speedrun".into(),
            is_own: true,
            is_hardcore: false,
            rom_file_id: Some(101),
            current: Some(R55Snap {
                id: 230,
                parent_id: None,
                save_id: 70,
                created: NOW + 1_000,
                device_id: Some("dev-chrome".into()),
                device_name: Some("Chrome on Android".into()),
                shape: "SINGLE",
                format: "native",
                is_hardcore: false,
                states: BTreeMap::new(),
            }),
        }],
        vec![R55File { id: 101, file_name: "Golden Sun.gba".into(), size: 1024, md5: None }],
        Some(101),
    );
    let dev = Pocket::new("dev-b");
    let ctx = Ctx {
        net: &server_custom,
        server: "http://romm",
        token: "tok",
        device_id: Some("dev-b"),
        data_dir: &dev.data,
        emulator: "gpsp",
        wanted: &|| true,
        gate: &open,
    };
    let rep = sync_game_report(&ctx, ROM, None, &dev.place);
    assert_eq!(rep.outcome, Outcome::Same);
    assert_eq!(rep.unsynced, UnsyncedSaves::OutsideDefault);
    assert!(dev.save().is_none(), "custom channel save must not overwrite local default slot");
    let (line, is_err) = crate::romm_page::manual_sync_line_for(&rep.outcome, rep.unsynced, &crate::romm_states::Up::Nothing, None, true);
    assert_eq!((line.as_str(), is_err), ("RomM has saves outside the default slot.", false));

    // 2. Confirmed `default` channel save B is in sync, while a newer legacy `autosave` row L sits held out of
    //    `channel.current` (RomM 5.5.2 bridge hold): never displaces B, and reports `OtherEmulatorOnRomm`.
    let server_held = Romm55Server::new(
        vec![
            R55Row {
                id: 80,
                slot: None,
                channel_id: Some("ch-def".into()),
                emulator: Some("gpsp".into()),
                core: Some("gpsp".into()),
                bytes: b"current-channel-B".to_vec(),
                updated: NOW + 1_000,
                device: Some("dev-b".into()),
                labels: Vec::new(),
                missing: false,
            },
            R55Row {
                id: 81,
                slot: Some("autosave".into()),
                channel_id: None,
                emulator: Some("RetroArch".into()),
                core: Some("mgba".into()),
                bytes: b"newer-held-out-L".to_vec(),
                updated: NOW + 5_000,
                device: Some("dev-a".into()),
                labels: Vec::new(),
                missing: false,
            },
        ],
        vec![R55Channel {
            id: "ch-def".into(),
            label: "default".into(),
            is_own: true,
            is_hardcore: false,
            rom_file_id: Some(101),
            current: Some(R55Snap {
                id: 240,
                parent_id: None,
                save_id: 80,
                created: NOW + 1_000,
                device_id: Some("dev-b".into()),
                device_name: Some("TrimUI Brick".into()),
                shape: "SINGLE",
                format: "native",
                is_hardcore: false,
                states: BTreeMap::new(),
            }),
        }],
        vec![R55File { id: 101, file_name: "Golden Sun.gba".into(), size: 1024, md5: None }],
        Some(101),
    );
    let dev2 = Pocket::new("dev-b");
    dev2.play(b"current-channel-B", NOW + 1_000);
    let ctx2 = Ctx {
        net: &server_held,
        server: "http://romm",
        token: "tok",
        device_id: Some("dev-b"),
        data_dir: &dev2.data,
        emulator: "gpsp",
        wanted: &|| true,
        gate: &open,
    };
    let rep2 = sync_game_report(&ctx2, ROM, None, &dev2.place);
    assert_eq!(rep2.outcome, Outcome::Same);
    assert_eq!(rep2.unsynced, UnsyncedSaves::OtherEmulatorOnRomm);
    assert_eq!(dev2.save().as_deref(), Some(&b"current-channel-B"[..]), "held-out row must never clobber current");
    let (line2, is_err2) = crate::romm_page::manual_sync_line_for(&rep2.outcome, rep2.unsynced, &crate::romm_states::Up::Nothing, None, true);
    assert_eq!((line2.as_str(), is_err2), ("RomM has a newer save from another emulator.", false));
}

/// Real local TCP HTTP end-to-end test against a RomM 5.5.2 HTTP server (via `romm_net::Plain`) verifying that
/// pulling BOTH battery save AND snapshot state bank works for a matching core (e.g. Brick `gpsp` <-> `"gpSP"`)
/// and honestly reports a core mismatch when RomM only holds another core's state (`"mGBA"`).
#[test]
fn romm_552_real_http_end_to_end_pull_battery_save_and_snapshot_state() {
    use std::io::{Read, Write};
    use std::net::TcpListener;
    use std::sync::Arc;
    use std::time::Duration;

    let save_bytes = b"real-http-battery-save-v552".to_vec();
    let save_md5 = crate::md5::hex(&save_bytes);
    let state_bytes = b"real-http-gpsp-auto-state-bytes-0123456789".to_vec();
    let state_md5 = crate::md5::hex(&state_bytes);
    let other_state_bytes = b"real-http-mgba-only-state-bytes-9876543210".to_vec();
    let other_state_md5 = crate::md5::hex(&other_state_bytes);

    let state_core = Arc::new(Mutex::new("gpSP".to_string()));
    let state_core_srv = state_core.clone();
    let save_bytes_srv = save_bytes.clone();
    let save_md5_srv = save_md5.clone();
    let state_bytes_srv = state_bytes.clone();
    let state_md5_srv = state_md5.clone();
    let other_state_bytes_srv = other_state_bytes.clone();
    let other_state_md5_srv = other_state_md5.clone();

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let stop_srv = Arc::new(AtomicBool::new(false));
    let stop_srv_t = stop_srv.clone();
    let srv = std::thread::spawn(move || {
        listener.set_nonblocking(true).unwrap();
        while !stop_srv_t.load(Ordering::Relaxed) {
            let Ok((mut stream, _)) = listener.accept() else {
                std::thread::sleep(Duration::from_millis(5));
                continue;
            };
            let _ = stream.set_read_timeout(Some(Duration::from_secs(2)));
            let mut req = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                match stream.read(&mut buf) {
                    Ok(0) => break,
                    Ok(n) => {
                        req.extend_from_slice(&buf[..n]);
                        if req.windows(4).any(|w| w == b"\r\n\r\n") {
                            break;
                        }
                    }
                    Err(_) => break,
                }
            }
            let first = String::from_utf8_lossy(&req).lines().next().unwrap_or("").to_string();
            let target = first.split_whitespace().nth(1).unwrap_or("/");
            let path = target.split('?').next().unwrap_or("/");
            let (status, ctype, body): (&str, &str, Vec<u8>) = match path {
                "/api/saves" => (
                    "200 OK",
                    "application/json",
                    serde_json::json!([{
                        "id": 501,
                        "rom_id": ROM,
                        "file_name": "Golden Sun.srm",
                        "file_size_bytes": save_bytes_srv.len(),
                        "updated_at": iso(NOW + 2_000),
                        "content_hash": save_md5_srv,
                        "slot": null,
                        "channel_id": "ch-http-default",
                        "emulator": "gpsp",
                        "origin_device_id": "dev-web",
                        "missing_from_fs": false,
                        "labels": []
                    }])
                    .to_string()
                    .into_bytes(),
                ),
                "/api/saves/501/content" => ("200 OK", "application/octet-stream", save_bytes_srv.clone()),
                "/api/states" => ("200 OK", "application/json", b"[]".to_vec()),
                "/api/states/701/content" => ("200 OK", "application/octet-stream", state_bytes_srv.clone()),
                "/api/states/702/content" => ("200 OK", "application/octet-stream", other_state_bytes_srv.clone()),
                "/api/devices/dev-web" => (
                    "200 OK",
                    "application/json",
                    serde_json::json!({ "name": "Chrome on Android" }).to_string().into_bytes(),
                ),
                p if p == format!("/api/roms/{ROM}") => {
                    let core = state_core_srv.lock().unwrap().clone();
                    let (st_id, st_len, st_md5) = if core == "gpSP" {
                        (701u64, state_bytes_srv.len(), state_md5_srv.as_str())
                    } else {
                        (702u64, other_state_bytes_srv.len(), other_state_md5_srv.as_str())
                    };
                    let mut states_obj = serde_json::Map::new();
                    states_obj.insert(
                        core,
                        serde_json::json!({
                            "auto": {
                                "id": st_id,
                                "file_name": "auto.state",
                                "file_size_bytes": st_len,
                                "content_hash": st_md5,
                                "created_at": iso(NOW + 2_000),
                                "updated_at": iso(NOW + 2_000),
                                "missing_from_fs": false
                            }
                        }),
                    );
                    (
                        "200 OK",
                        "application/json",
                        serde_json::json!({
                            "id": ROM,
                            "is_physical": false,
                            "channel_file_id": 101,
                            "files": [
                                { "id": 101, "file_name": "Golden Sun.gba", "file_size_bytes": 1024, "category": "game", "missing_from_fs": false },
                                { "id": 102, "file_name": "Manual.pdf", "file_size_bytes": 2048, "category": "doc", "missing_from_fs": false }
                            ],
                            "user_channels": [{
                                "id": "ch-http-default",
                                "label": "default",
                                "is_own": true,
                                "is_hardcore": false,
                                "rom_id": ROM,
                                "rom_file_id": 101,
                                "created_at": iso(NOW + 1_000),
                                "current_snapshot_id": 300,
                                "current": {
                                    "id": 300,
                                    "parent_snapshot_id": null,
                                    "channel_id": "ch-http-default",
                                    "is_hardcore": false,
                                    "created_at": iso(NOW + 2_000),
                                    "device": { "id": "dev-web", "name": "Chrome on Android", "is_own": true },
                                    "save": {
                                        "id": 501,
                                        "file_size_bytes": save_bytes_srv.len(),
                                        "content_hash": save_md5_srv,
                                        "shape": "SINGLE",
                                        "format": "native",
                                        "emulator": "gpsp",
                                        "core": "gpsp"
                                    },
                                    "states": serde_json::Value::Object(states_obj)
                                }
                            }]
                        })
                        .to_string()
                        .into_bytes(),
                    )
                }
                _ => ("404 Not Found", "text/plain", b"not found".to_vec()),
            };
            let head = format!(
                "HTTP/1.1 {status}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            let _ = stream.write_all(head.as_bytes());
            let _ = stream.write_all(&body);
            let _ = stream.flush();
        }
    });

    let server_url = format!("http://{addr}");
    let net = crate::romm_net::Plain::new();
    let open = Gate::default();
    let stop = AtomicBool::new(false);

    // Case 1: Same core name (`gpsp` on Brick <-> `"gpSP"` in RomM 5.5.2 snapshot bank): the save comes; the state, another
    // program's (the browser's), is counted as one Continue can't load and never taken (another build of the core refuses
    // pocket-core's moments and the other way round).
    let p1 = Pocket::new("dev-brick");
    let rom_path1 = p1._dir.path().join("roms/gba/Golden Sun.gba");
    std::fs::create_dir_all(rom_path1.parent().unwrap()).unwrap();
    std::fs::write(&rom_path1, b"rom").unwrap();
    let moments1 = crate::romm_states::Moments {
        base: p1._dir.path().join("states/gba/Golden Sun"),
        rom: rom_path1,
        mark_beside: true,
    };
    let ctx1 = Ctx {
        net: &net,
        server: &server_url,
        token: "tok",
        device_id: Some("dev-brick"),
        data_dir: &p1.data,
        emulator: "gpsp",
        wanted: &|| true,
        gate: &open,
    };
    let save_rep1 = sync_game_report(&ctx1, ROM, None, &p1.place);
    assert_eq!(save_rep1.outcome, Outcome::Fetched { from: Some("Chrome on Android".into()) });
    assert_eq!(p1.save().as_deref(), Some(save_bytes.as_slice()));
    let word1 = crate::romm_states::save_word(p1.save().as_deref());
    let st_rep1 = crate::romm_states::before_start_report(&ctx1, ROM, None, "gpsp", &moments1, None, &word1, &stop);
    assert_eq!(st_rep1.down, crate::romm_states::Down::Skipped(crate::romm_states::Skip::NoneForCore { others: Vec::new() }));
    assert_eq!(st_rep1.foreign_states, 1);
    assert!(!moments1.auto().exists(), "the browser's state never lands as pocket-core's Continue");
    let (line1, err1) = crate::romm_page::manual_sync_line_for(&save_rep1.outcome, save_rep1.unsynced, &crate::romm_states::Up::Nothing, Some(&st_rep1), true);
    assert_eq!((line1.as_str(), err1), ("Save from RomM, but Continue was skipped.", false));

    // Case 2: Incompatible core (`gpsp` on Brick vs `"mGBA"` only on RomM) pulls save, skips state, and reports honestly.
    *state_core.lock().unwrap() = "mGBA".into();
    let p2 = Pocket::new("dev-brick");
    let rom_path2 = p2._dir.path().join("roms/gba/Golden Sun.gba");
    std::fs::create_dir_all(rom_path2.parent().unwrap()).unwrap();
    std::fs::write(&rom_path2, b"rom").unwrap();
    let moments2 = crate::romm_states::Moments {
        base: p2._dir.path().join("states/gba/Golden Sun"),
        rom: rom_path2,
        mark_beside: true,
    };
    let ctx2 = Ctx {
        net: &net,
        server: &server_url,
        token: "tok",
        device_id: Some("dev-brick"),
        data_dir: &p2.data,
        emulator: "gpsp",
        wanted: &|| true,
        gate: &open,
    };
    let save_rep2 = sync_game_report(&ctx2, ROM, None, &p2.place);
    assert_eq!(save_rep2.outcome, Outcome::Fetched { from: Some("Chrome on Android".into()) });
    let word2 = crate::romm_states::save_word(p2.save().as_deref());
    let st_rep2 = crate::romm_states::before_start_report(&ctx2, ROM, None, "gpsp", &moments2, None, &word2, &stop);
    assert_eq!(
        st_rep2.down,
        crate::romm_states::Down::Skipped(crate::romm_states::Skip::NoneForCore { others: vec!["mgba".into()] }),
    );
    assert!(!moments2.auto().exists(), "incompatible mGBA state must never be written for gpSP");
    let (line2, err2) = crate::romm_page::manual_sync_line_for(&save_rep2.outcome, save_rep2.unsynced, &crate::romm_states::Up::Nothing, Some(&st_rep2), true);
    assert_eq!((line2.as_str(), err2), ("Save from RomM. State on RomM is for another core.", false));

    stop_srv.store(true, Ordering::Relaxed);
    let _ = srv.join();
}

fn snap_of(id: u64, save_id: u64, created: u64, device_name: &str) -> R55Snap {
    R55Snap {
        id,
        parent_id: None,
        save_id,
        created,
        device_id: Some("dev-chrome".into()),
        device_name: Some(device_name.into()),
        shape: "SINGLE",
        format: "native",
        is_hardcore: false,
        states: BTreeMap::new(),
    }
}

fn save_row(id: u64, channel_id: &str, bytes: &[u8], updated: u64) -> R55Row {
    R55Row {
        id,
        slot: None,
        channel_id: Some(channel_id.into()),
        emulator: Some("gpsp".into()),
        core: Some("gpsp".into()),
        bytes: bytes.to_vec(),
        updated,
        device: Some("dev-chrome".into()),
        labels: Vec::new(),
        missing: false,
    }
}

fn own_channel(id: &str, label: &str, rom_file_id: Option<u64>, current: Option<R55Snap>) -> R55Channel {
    R55Channel { id: id.into(), label: label.into(), is_own: true, is_hardcore: false, rom_file_id, current }
}

/// Invariant (`Run::apart`): only a first meeting (no save ever agreed on this game) lets RomM's save win without
/// comparing times. A save agreed on before for the same save line, which RomM now names differently (the same channel
/// UUID relinked to a new file ID after a rescan, or the sole unlinked `default` channel of a game with one game file
/// taken as a fallback), is no first meeting: a newer save here wins and RomM's older one is kept here, never the other
/// way round. Another disc of a game of several files stays a first meeting (covered by
/// `romm_552_multiple_default_channels_bind_read_write_and_base_to_same_file_and_uuid`).
#[test]
fn rebound_channel_or_unlinked_fallback_never_replaces_a_newer_save_here() {
    let open = Gate::default();
    let older_romm = b"romm-older-save".to_vec();
    for (case, channel_id, base_channel) in [("same channel UUID, new file ID", "ch-old", "ch-old"), ("unlinked fallback channel", "ch-unlinked", "ch-old")] {
        let server = Romm55Server::new(
            vec![save_row(60, channel_id, &older_romm, NOW + 1_800)],
            vec![own_channel(channel_id, "default", None, Some(snap_of(220, 60, NOW + 1_800, "Chrome on Android")))],
            vec![R55File { id: 202, file_name: "Golden Sun.gba".into(), size: 1024, md5: None }],
            Some(202),
        );
        let dev = Pocket::new("dev-b");
        // Agreed earlier on file 101 (before RomM's rescan gave the game file ID 202), then played on here.
        update_book(&dev.data, |bk| {
            bk.games.insert(
                ROM,
                Base { md5: crate::md5::hex(b"agreed-before-rescan"), id: 59, channel_id: Some(base_channel.into()), rom_file_id: Some(101), ..Base::default() },
            );
        });
        dev.play(b"newer-local-play", NOW + 50_000);
        let ctx = Ctx { net: &server, server: "http://romm", token: "tok", device_id: Some("dev-b"), data_dir: &dev.data, emulator: "gpsp", wanted: &|| true, gate: &open };
        assert_eq!(sync_game(&ctx, ROM, &dev.place), Outcome::KeptOurs, "{case}: the newer save here must win");
        assert_eq!(dev.save().as_deref(), Some(&b"newer-local-play"[..]), "{case}: the newer save here stays");
        assert!(dev.kept().contains(&older_romm), "{case}: RomM's older save is kept here");
        assert_eq!(server.current_bytes(channel_id).as_deref(), Some(&b"newer-local-play"[..]), "{case}: RomM gets the newer save");
    }

    // The same rule the other way round: RomM's save is newer, so it comes and the one here is kept.
    let server = Romm55Server::new(
        vec![save_row(60, "ch-unlinked", b"romm-newer-save", NOW + 90_000)],
        vec![own_channel("ch-unlinked", "default", None, Some(snap_of(220, 60, NOW + 90_000, "Chrome on Android")))],
        vec![R55File { id: 202, file_name: "Golden Sun.gba".into(), size: 1024, md5: None }],
        Some(202),
    );
    let dev = Pocket::new("dev-b");
    update_book(&dev.data, |bk| {
        bk.games.insert(ROM, Base { md5: crate::md5::hex(b"agreed"), id: 59, channel_id: Some("ch-old".into()), rom_file_id: Some(101), ..Base::default() });
    });
    dev.play(b"older-local-play", NOW + 50_000);
    let ctx = Ctx { net: &server, server: "http://romm", token: "tok", device_id: Some("dev-b"), data_dir: &dev.data, emulator: "gpsp", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx, ROM, &dev.place), Outcome::KeptTheirs { from: Some("Chrome on Android".into()) });
    assert_eq!(dev.save().as_deref(), Some(&b"romm-newer-save"[..]));
    assert!(dev.kept().contains(&b"older-local-play".to_vec()));
}

/// File and disc choice on RomM 5.5+: `channel_file_id` naming a non-game attachment is never the target, the sole
/// unlinked `default` channel is only taken with exactly one active game file, and a game of several files whose launched
/// file is unknown never takes another disc's channel.
#[test]
fn channel_file_id_attachments_unlinked_fallback_and_unknown_disc_never_pick_the_wrong_file() {
    let open = Gate::default();

    // 1. `channel_file_id` names the manual (`doc`): the game's own channel (the sole game file 101) is used.
    let server = Romm55Server::new(
        vec![save_row(70, "ch-game", b"game-file-save", NOW + 1_000)],
        vec![own_channel("ch-game", "default", Some(101), Some(snap_of(230, 70, NOW + 1_000, "Chrome on Android")))],
        vec![
            R55File { id: 101, file_name: "Golden Sun.gba".into(), size: 1024, md5: None },
            R55File { id: 102, file_name: "Manual.pdf".into(), size: 2048, md5: None },
        ],
        Some(102),
    );
    server.file_categories.lock().unwrap().insert(101, "game".into());
    server.file_categories.lock().unwrap().insert(102, "doc".into());
    let dev = Pocket::new("dev-b");
    let ctx = Ctx { net: &server, server: "http://romm", token: "tok", device_id: Some("dev-b"), data_dir: &dev.data, emulator: "gpsp", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx, ROM, &dev.place), Outcome::Fetched { from: Some("Chrome on Android".into()) });
    assert_eq!(dev.save().as_deref(), Some(&b"game-file-save"[..]));

    // 2. RomM lists no game file at all: the sole unlinked `default` channel can't be proven to be this game's file.
    let server = Romm55Server::new(
        vec![save_row(71, "ch-unlinked", b"unproven-save", NOW + 1_000)],
        vec![own_channel("ch-unlinked", "default", None, Some(snap_of(231, 71, NOW + 1_000, "Chrome on Android")))],
        Vec::new(),
        Some(101),
    );
    let dev = Pocket::new("dev-b");
    dev.play(b"save-here", NOW + 500);
    let ctx = Ctx { net: &server, server: "http://romm", token: "tok", device_id: Some("dev-b"), data_dir: &dev.data, emulator: "gpsp", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx, ROM, &dev.place), Outcome::Waiting(Failure::NotRomm));
    assert_eq!(dev.save().as_deref(), Some(&b"save-here"[..]));
    assert_eq!(server.snapshot_uploads.load(Ordering::Relaxed), 0);

    // 3. Two discs, the launched one unknown (no `channel_file_id`, no hint), only Disc 2 has a channel: never taken.
    let server = Romm55Server::new(
        vec![save_row(72, "ch-disc2", b"disc2-save", NOW + 1_000)],
        vec![own_channel("ch-disc2", "default", Some(202), Some(snap_of(232, 72, NOW + 1_000, "Chrome on Android")))],
        vec![
            R55File { id: 101, file_name: "Game (Disc 1).cue".into(), size: 120, md5: None },
            R55File { id: 202, file_name: "Game (Disc 2).cue".into(), size: 120, md5: None },
        ],
        None,
    );
    let dev = Pocket::new("dev-b");
    dev.play(b"disc1-save-here", NOW + 500);
    let ctx = Ctx { net: &server, server: "http://romm", token: "tok", device_id: Some("dev-b"), data_dir: &dev.data, emulator: "gpsp", wanted: &|| true, gate: &open };
    assert_eq!(sync_game(&ctx, ROM, &dev.place), Outcome::Waiting(Failure::NotRomm));
    assert_eq!(dev.save().as_deref(), Some(&b"disc1-save-here"[..]), "Disc 2's save never lands on an unknown disc");
    assert!(dev.kept().is_empty());
    assert_eq!(server.snapshot_uploads.load(Ordering::Relaxed), 0, "nothing goes up to Disc 2's channel");
}

/// Manual sync never says "Up to date" while another own channel of the same game file holds a different save, even
/// when the `default` channel's save matches the one here; another disc's channel is that disc's save, not a miss.
#[test]
fn other_channel_save_is_reported_even_when_the_default_save_matches() {
    let open = Gate::default();
    let same = b"agreed-save".to_vec();
    let server = Romm55Server::new(
        vec![save_row(80, "ch-default", &same, NOW + 1_000), save_row(81, "ch-retroarch", b"retroarch-channel-save", NOW + 2_000), save_row(82, "ch-disc2", b"disc2-save", NOW + 3_000)],
        vec![
            own_channel("ch-default", "default", Some(101), Some(snap_of(240, 80, NOW + 1_000, "Chrome on Android"))),
            own_channel("ch-retroarch", "RetroArch", Some(101), Some(snap_of(241, 81, NOW + 2_000, "Chrome on Android"))),
            own_channel("ch-disc2", "default", Some(202), Some(snap_of(242, 82, NOW + 3_000, "Chrome on Android"))),
        ],
        vec![
            R55File { id: 101, file_name: "Game (Disc 1).cue".into(), size: 120, md5: None },
            R55File { id: 202, file_name: "Game (Disc 2).cue".into(), size: 120, md5: None },
        ],
        Some(101),
    );
    let dev = Pocket::new("dev-b");
    dev.play(&same, NOW + 1_000);
    let ctx = Ctx { net: &server, server: "http://romm", token: "tok", device_id: Some("dev-b"), data_dir: &dev.data, emulator: "gpsp", wanted: &|| true, gate: &open };
    let rep = sync_game_report(&ctx, ROM, None, &dev.place);
    assert_eq!(rep.outcome, Outcome::Same);
    assert_eq!(rep.unsynced, UnsyncedSaves::OutsideDefault);
    let (line, is_err) = crate::romm_page::manual_sync_line_for(&rep.outcome, rep.unsynced, &crate::romm_states::Up::Nothing, None, true);
    assert_ne!(line, "Up to date");
    assert_eq!((line.as_str(), is_err), ("RomM has saves outside the default slot.", false));

    // Without the other label's channel only Disc 2's channel is left: that is no save this sync misses.
    server.channels.lock().unwrap().retain(|c| c.id != "ch-retroarch");
    let rep = sync_game_report(&ctx, ROM, None, &dev.place);
    assert_eq!((rep.outcome, rep.unsynced), (Outcome::Same, UnsyncedSaves::None));
}

/// Pause exactly inside POST, after staging and the last gate check.
struct DelayedPost<'a> {
    server: &'a dyn Net,
    before: &'a (dyn Fn() + Send + Sync),
    after: &'a (dyn Fn() + Send + Sync),
    lose_reply: bool,
}

impl Net for DelayedPost<'_> {
    fn call(&self, m: &str, u: &str, t: Option<&str>, j: Option<&str>) -> Answer {
        self.server.call(m, u, t, j)
    }
    fn fetch(&self, u: &str, t: &str, p: &Path, s: u64, st: &AtomicBool, pr: &(dyn Fn(u64) + Sync)) -> Fetched {
        self.server.fetch(u, t, p, s, st, pr)
    }
    fn upload(&self, u: &str, t: &str, f: &str, n: &str, file: &Path) -> Answer {
        self.upload_with_fields(u, t, &[], f, n, file)
    }
    fn upload_with_fields(&self, u: &str, t: &str, fields: &[(&str, &str)], f: &str, n: &str, file: &Path) -> Answer {
        (self.before)();
        let reply = self.server.upload_with_fields(u, t, fields, f, n, file);
        (self.after)();
        if self.lose_reply { Answer::none() } else { reply }
    }
}

fn save_ctx<'a>(net: &'a dyn Net, pocket: &'a Pocket, gate: &'a Gate) -> Ctx<'a> {
    Ctx { net, server: "http://romm", token: "tok", device_id: Some(pocket.device), data_dir: &pocket.data,
        emulator: "pocket-ui", wanted: &|| true, gate }
}

fn rescanned_game(remote: &[u8]) -> (Pocket, Romm55Server) {
    let a = Pocket::new("dev-a");
    update_book(&a.data, |book| {
        book.games.insert(ROM, Base {
            channel_id: Some("ch-old".into()), rom_file_id: Some(101),
            ..base(&crate::md5::hex(b"agreed"), 59)
        });
    });
    let server = Romm55Server::new(
        vec![save_row(60, "ch-new", remote, NOW + 100)],
        vec![own_channel("ch-new", "default", Some(202), Some(snap_of(220, 60, NOW + 100, "Browser")))],
        vec![R55File { id: 202, file_name: "Golden Sun.gba".into(), size: 1024, md5: None }],
        Some(202),
    );
    (a, server)
}

fn retry_after_rescan(a: &Pocket, server: &Romm55Server, gate: &Gate, expected: Outcome) {
    let outcome = sync_game(&save_ctx(server, a, gate), ROM, &a.place);
    assert_eq!(a.save().unwrap(), b"newer local", "retry replaced local progress ({outcome:?})");
    assert_eq!(server.current_bytes("ch-new").unwrap(), b"newer local");
    assert_eq!(outcome, expected);
}

fn failed_rescan_post(remote: &[u8], expected: Outcome) {
    let (a, server) = rescanned_game(remote);
    let gate = Gate::default();
    a.play(b"newer local", NOW + 200);
    server.reject_next_snapshot.store(true, Ordering::Relaxed);
    assert_eq!(sync_game(&save_ctx(&server, &a, &gate), ROM, &a.place), Outcome::Waiting(Failure::Server(503)));
    assert_eq!(server.current_bytes("ch-new").unwrap(), remote);
    retry_after_rescan(&a, &server, &gate, expected);
}

#[test]
fn rescan_failed_post_retries_against_the_agreed_save() {
    failed_rescan_post(b"agreed", Outcome::Sent);
}

#[test]
fn rescan_failed_post_retries_against_an_older_divergent_save() {
    failed_rescan_post(b"older remote", Outcome::KeptOurs);
}

#[test]
fn rescan_stop_before_post_keeps_newer_local_play() {
    // The upload asks for its filename after recording the pending save, before the final stop check.
    struct StopBeforePost<'a>(&'a BackupPlace, &'a LaunchSave);
    impl Place for StopBeforePost<'_> {
        fn read(&self) -> std::io::Result<Option<(Vec<u8>, u64)>> { self.0.read() }
        fn install(&self, bytes: &[u8], at: u64, still: &dyn Fn() -> Result<(), String>) -> Result<(), String> {
            self.0.install(bytes, at, still)
        }
        fn keep(&self, bytes: &[u8]) -> Result<(), String> { self.0.keep(bytes) }
        fn name(&self) -> String {
            self.1.stop.store(true, Ordering::Release);
            self.0.name()
        }
        fn keeps_history(&self) -> bool { false }
        fn files(&self) -> Option<Files> { self.0.files() }
    }
    let (a, server) = rescanned_game(b"older remote");
    let gate = Gate::default();
    let launch = LaunchSave::default();
    a.play(b"newer local", NOW + 200);
    let ctx = save_ctx(&server, &a, &gate);
    assert_eq!(sync_launch(&ctx, ROM, None, &StopBeforePost(&a.place, &launch), &launch).outcome, Outcome::Late);
    assert_eq!(server.snapshot_uploads.load(Ordering::Relaxed), 0);
    retry_after_rescan(&a, &server, &gate, Outcome::KeptOurs);
}

#[test]
fn rescan_failed_install_keeps_progress_made_before_retry() {
    let (a, server) = rescanned_game(b"remote play");
    let gate = Gate::default();
    a.play(b"older local", NOW);
    // Block the backup needed to install RomM's save, then play on before the next sync.
    std::fs::write(&a.place.backups, b"blocked").unwrap();
    let outcome = sync_game(&save_ctx(&server, &a, &gate), ROM, &a.place);
    assert!(matches!(outcome, Outcome::Failed(_)), "{outcome:?}");
    assert_eq!(a.save().unwrap(), b"older local");
    std::fs::remove_file(&a.place.backups).unwrap();
    a.play(b"newer local", NOW + 200);
    retry_after_rescan(&a, &server, &gate, Outcome::KeptOurs);
}

#[test]
fn rescan_save_kept_aside_does_not_replace_later_play() {
    let (a, server) = rescanned_game(b"remote play");
    let gate = Gate::default();
    a.play(b"older local", NOW);
    let ctx = save_ctx(&server, &a, &gate);
    let place = WithContinue(&a.place, NOW + 150);
    assert_eq!(sync_game(&ctx, ROM, &place), Outcome::KeptAside);
    assert_eq!(sync_game(&ctx, ROM, &place), Outcome::Same);
    a.play(b"newer local", NOW + 200);
    retry_after_rescan(&a, &server, &gate, Outcome::KeptOurs);
}

#[test]
fn rescan_quiet_retry_never_sends_an_older_save_under_continue() {
    let (a, server) = rescanned_game(b"agreed");
    let gate = Gate::default();
    a.play(b"older local", NOW);
    let ctx = save_ctx(&server, &a, &gate);
    let place = WithContinue(&a.place, NOW + 150);
    assert_eq!(sync_game(&ctx, ROM, &place), Outcome::KeptAside);
    assert_eq!(sync_game(&ctx, ROM, &place), Outcome::Same);
    assert_eq!(server.current_bytes("ch-new").unwrap(), b"agreed");
    assert_eq!(server.snapshot_uploads.load(Ordering::Relaxed), 0);
}

#[test]
fn romm_launch_cancel_during_post_keeps_later_progress() {
    for wake in [false, true] {
        let server = Romm::default();
        let a = Pocket::new("dev-a");
        let gate = Gate::default();
        let launch = LaunchSave::default();
        a.play(b"offline", NOW);
        update_book(&a.data, |b| b.games.entry(ROM).or_default().waiting = true);
        let cancel = || {
            launch.stop.store(true, Ordering::Release);
            gate.close();
            a.play(b"next level", NOW - 100);
        };
        let net = DelayedPost { server: &server, before: &cancel, after: &|| {}, lose_reply: false };
        let ctx = save_ctx(&net, &a, &gate);
        if wake {
            sync_wake(&ctx, ROM, None, &a.place, &gate.romm_woke().unwrap());
        } else {
            sync_launch(&ctx, ROM, None, &a.place, &launch);
        }
        let landed = server.newest(ROM).unwrap();
        assert_eq!(landed.bytes, b"offline");
        let recorded = Book::load(&a.data).games[&ROM].clone();
        gate.open();
        assert_eq!(a.sync_gated(&server, Some(&gate)), Outcome::Sent);
        assert_eq!(a.save().unwrap(), b"next level");
        assert_eq!(server.newest(ROM).unwrap().bytes, b"next level");
        assert_eq!((recorded.md5, recorded.id), (crate::md5::hex(b"offline"), landed.id));
    }
}

#[test]
fn romm_launch_lost_post_reply_recovers_even_without_a_clock() {
    for time in [1, NOW] {
        let server = Romm::default();
        let a = Pocket::new("dev-a");
        let gate = Gate::default();
        a.play(b"offline", time);
        let net = DelayedPost { server: &server, before: &|| {}, after: &|| {}, lose_reply: true };
        assert!(matches!(sync_game(&save_ctx(&net, &a, &gate), ROM, &a.place), Outcome::Waiting(_)));
        a.play(b"next level", time + 1);
        assert_eq!(a.sync(&server), Outcome::Sent);
        assert_eq!(a.save().unwrap(), b"next level");
        assert_eq!(server.newest(ROM).unwrap().bytes, b"next level");
    }
}

#[test]
fn romm_launch_after_rename_reports_the_installed_save_before_worker_reply() {
    struct CancelAfterRename<'a>(&'a BackupPlace, &'a LaunchSave);
    impl Place for CancelAfterRename<'_> {
        fn read(&self) -> std::io::Result<Option<(Vec<u8>, u64)>> { self.0.read() }
        fn install(&self, bytes: &[u8], at: u64, still: &dyn Fn() -> Result<(), String>) -> Result<(), String> {
            self.0.install(bytes, at, still)?;
            self.1.stop.store(true, Ordering::Release);
            Ok(())
        }
        fn keep(&self, bytes: &[u8]) -> Result<(), String> { self.0.keep(bytes) }
        fn name(&self) -> String { self.0.name() }
        fn keeps_history(&self) -> bool { false }
    }
    let server = Romm::default();
    server.add(ROM, b"remote", None);
    let a = Pocket::new("dev-a");
    a.play(b"offline", NOW);
    let gate = Gate::default();
    let launch = LaunchSave::default();
    sync_launch(&save_ctx(&server, &a, &gate), ROM, None, &CancelAfterRename(&a.place, &launch), &launch);
    gate.close();
    assert_eq!(a.save().unwrap(), b"remote");
    let note = crate::romm_page::start_note_in(crate::i18n::Lang::En, &launch.outcome(None), "Game", false, true).unwrap();
    assert!(note.contains("took RomM's save") && note.contains("Older saves"), "{note}");
    a.play(b"next level", 1);
    gate.open();
    assert_eq!(a.sync_gated(&server, Some(&gate)), Outcome::Sent);
    assert_eq!(server.newest(ROM).unwrap().bytes, b"next level");
}

#[test]
fn romm_launch_snapshot_conflict_while_wake_post_is_in_flight() {
    use std::sync::mpsc;
    use std::time::Duration;
    let server = Romm55Server::new(vec![], vec![own_channel("line", "default", Some(101), None)],
        vec![R55File { id: 101, file_name: "Golden Sun.gba".into(), size: 1024, md5: None }], Some(101));
    let a = Pocket::new("dev-a");
    a.play(b"offline", 1);
    let gate = Gate::default();
    let pass = gate.romm_woke().unwrap();
    let (started, ready) = mpsc::channel();
    let (release, stalled) = mpsc::channel();
    let (accepted, landed) = mpsc::channel();
    let (stalled, landed) = (Mutex::new(stalled), Mutex::new(landed));
    let timeout = Duration::from_secs(10);
    let wake = DelayedPost { server: &server, before: &|| {
        started.send(()).unwrap();
        stalled.lock().unwrap().recv_timeout(timeout).unwrap();
    }, after: &|| accepted.send(()).unwrap(), lose_reply: false };
    let launch = DelayedPost { server: &server, before: &|| {
        release.send(()).unwrap();
        landed.lock().unwrap().recv_timeout(timeout).unwrap();
    }, after: &|| {}, lose_reply: false };
    std::thread::scope(|scope| {
        scope.spawn(|| sync_wake(&save_ctx(&wake, &a, &gate), ROM, None, &a.place, &pass));
        ready.recv_timeout(timeout).unwrap();
        // Identical bytes take the server's unchanged fast path. New local
        // progress races the earlier POST against the same snapshot parent.
        a.play(b"second", 2);
        assert_eq!(sync_game(&save_ctx(&launch, &a, &gate), ROM, &a.place), Outcome::Waiting(Failure::Server(409)));
    });
    assert_eq!(server.current_bytes("line").unwrap(), b"offline");
    a.play(b"next level", 3);
    assert_eq!(sync_game(&save_ctx(&server, &a, &gate), ROM, &a.place), Outcome::Sent);
    assert_eq!(a.save().unwrap(), b"next level");
    assert_eq!(server.current_bytes("line").unwrap(), b"next level");
}

#[test]
fn romm_launch_cancelled_wake_releases_slot_before_http_returns() {
    let gate = Gate::default();
    let first = gate.romm_woke().unwrap();
    assert!(gate.romm_woke().is_none());
    gate.cancel_wake();
    let next = gate.romm_woke().expect("next wake must sync while the first still holds its handle");
    let server = Romm::default();
    server.add(ROM, b"new", None);
    let a = Pocket::new("dev-a");
    let ctx = save_ctx(&server, &a, &gate);
    sync_wake(&ctx, ROM, None, &a.place, &next);
    assert_eq!(a.save().unwrap(), b"new");
    server.add(ROM, b"later", None);
    sync_wake(&ctx, ROM, None, &a.place, &first);
    assert_eq!(a.save().unwrap(), b"new");
}

#[test]
fn romm_launch_late_wake_receipt_cannot_replace_a_newer_agreement() {
    let server = Romm::default();
    let a = Pocket::new("dev-a");
    let gate = Gate::default();
    let first = gate.romm_woke().unwrap();
    a.play(b"first", NOW);
    let next = || {
        gate.cancel_wake();
        let pass = gate.romm_woke().expect("the next wake can sync during the stalled POST");
        a.play(b"second", NOW + 100);
        assert_eq!(sync_wake(&save_ctx(&server, &a, &gate), ROM, None, &a.place, &pass).outcome, Outcome::Sent);
    };
    let delayed = DelayedPost { server: &server, before: &|| {}, after: &next, lose_reply: false };
    sync_wake(&save_ctx(&delayed, &a, &gate), ROM, None, &a.place, &first);
    assert_eq!(Book::load(&a.data).games[&ROM].md5, crate::md5::hex(b"second"));
    a.play(b"third", 1);
    assert_eq!(a.sync(&server), Outcome::Sent);
    assert_eq!(server.newest(ROM).unwrap().bytes, b"third");
}

#[test]
fn romm_launch_unpair_during_post_does_not_restore_the_book() {
    let a = Pocket::new("dev-a");
    let server = Romm::default();
    let gate = Gate::default();
    let launch = LaunchSave::default();
    let paired = AtomicBool::new(true);
    a.play(b"first", NOW);
    let unpair = || {
        paired.store(false, Ordering::Release);
        launch.stop.store(true, Ordering::Release);
        std::fs::remove_file(Book::path(&a.data)).unwrap();
    };
    let net = DelayedPost { server: &server, before: &unpair, after: &|| {}, lose_reply: false };
    let ctx = Ctx { wanted: &|| paired.load(Ordering::Acquire), ..save_ctx(&net, &a, &gate) };
    sync_launch(&ctx, ROM, None, &a.place, &launch);
    assert_eq!(server.newest(ROM).unwrap().bytes, b"first");
    assert!(!Book::path(&a.data).exists());
}

/// Both places a save from RomM can go to are the game's: while it plays, or something else is at its files, the save stays as
/// it is, and RomM's comes with the next sync.
#[test]
fn a_save_from_romm_waits_for_the_games_lock() {
    use crate::moments::{outside, tests::locks::waits};
    let d = crate::testutil::TestDir::new("romm-lock");
    let (roms, states) = (d.join("roms"), d.join("roms/savestates"));
    let sram = roms.join("gba/Golden Sun.srm");
    std::fs::create_dir_all(sram.parent().unwrap()).unwrap();
    std::fs::write(&sram, b"ours").unwrap();
    let place = HistoryPlace { history_root: roms.join("backup").join(crate::save_history::DIR_NAME), save_root: roms.clone(), states_dir: states.clone(), system: "gba".into(), rom_stem: "Golden Sun".into(), sram_path: sram.clone() };
    waits("RomM, history", &outside::data_dir(), &states.join("gba/Golden Sun"), &[&roms], &mut || match place.install(b"RomM's", 1_750_000_000, &|| Ok(())) {
        Ok(()) => true,
        Err(e) => {
            assert_eq!(e, CHANGED);
            false
        }
    });
    assert_eq!(place.read().unwrap(), Some((b"RomM's".to_vec(), 1_750_000_000)), "with the time it was played");

    // The Android player's folder, which an import exchanges as a whole.
    let files = d.join("files");
    let sram = files.join("saves/00000000000000aa/Golden Sun.srm");
    std::fs::create_dir_all(sram.parent().unwrap()).unwrap();
    std::fs::write(&sram, b"ours").unwrap();
    let place = BackupPlace { sram_path: sram, backups: files.join("backups"), states: None };
    waits("RomM, backup", &files, &files.join("states/00000000000000aa/.cores/armgba/Golden Sun"), &[&files.join("saves"), &files.join("backups")], &mut || {
        place.install(b"RomM's", 1_750_000_000, &|| Ok(())).is_ok()
    });
    assert_eq!(place.read().unwrap(), Some((b"RomM's".to_vec(), 1_750_000_000)));
}

// ---- Late uploads, interrupted replacements and the player's choice -------------------------------------------------

/// Nothing of an upload arrives, and nobody says so.
struct LostPost<'a>(&'a dyn Net);

impl Net for LostPost<'_> {
    fn call(&self, m: &str, u: &str, t: Option<&str>, j: Option<&str>) -> Answer {
        self.0.call(m, u, t, j)
    }
    fn fetch(&self, u: &str, t: &str, p: &Path, s: u64, st: &AtomicBool, pr: &(dyn Fn(u64) + Sync)) -> Fetched {
        self.0.fetch(u, t, p, s, st, pr)
    }
    fn upload(&self, _: &str, _: &str, _: &str, _: &str, _: &Path) -> Answer {
        Answer::none()
    }
    fn upload_with_fields(&self, _: &str, _: &str, _: &[(&str, &str)], _: &str, _: &str, _: &Path) -> Answer {
        Answer::none()
    }
}

fn two_saves() -> Outcome {
    Outcome::Failed(TWO_SAVES.into())
}

fn choose(a: &Pocket, net: &dyn Net, choice: choice::Choice) -> choice::Resolved {
    let gate = Gate::default();
    let seen = choice::open(&a.data, ROM, &a.place).expect("there is something to choose");
    choice::resolve(&save_ctx(net, a, &gate), ROM, None, &a.place, &seen, choice, &AtomicBool::new(false))
}

/// A's "late run" went up without an answer, B's later save took its place on A. The upload hasn't arrived yet.
fn replaced_while_its_upload_was_lost(romm: &Romm) -> (Pocket, Pocket) {
    let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
    a.play(b"start", NOW);
    a.sync(romm);
    b.sync(romm);
    a.play(b"late run", NOW + 10);
    let gate = Gate::default();
    assert!(matches!(sync_game(&save_ctx(&LostPost(romm), &a, &gate), ROM, &a.place), Outcome::Waiting(_)));
    b.play(b"B", NOW + 100);
    assert_eq!(b.sync(romm), Outcome::Sent);
    (a, b)
}

#[test]
fn a_renamed_games_agreed_save_is_not_lost_when_its_upload_fails_first() {
    // RomM lists the game anew with an older save on top. Ours is still the agreed one, and newer.
    let (a, server) = rescanned_game(b"older remote");
    let gate = Gate::default();
    a.play(b"agreed", NOW + 200);
    server.reject_next_snapshot.store(true, Ordering::Relaxed);
    assert_eq!(sync_game(&save_ctx(&server, &a, &gate), ROM, &a.place), Outcome::Waiting(Failure::Server(503)));
    assert_eq!(sync_game(&save_ctx(&server, &a, &gate), ROM, &a.place), Outcome::KeptOurs);
    assert_eq!(a.save().unwrap(), b"agreed");
    assert_eq!(server.current_bytes("ch-new").unwrap(), b"agreed");
}

#[test]
fn a_late_upload_never_replaces_newer_play_unasked() {
    for unpaired in ["never", "after B's save came", "before B's save came"] {
        let romm = Romm::default();
        let (mut a, b) = replaced_while_its_upload_was_lost(&romm);
        // Pairing again gives the Pocket another id on RomM.
        if unpaired == "before B's save came" {
            forget(&a.data);
            a.device = "dev-a2";
        }
        assert!(matches!(a.sync(&romm), Outcome::KeptTheirs { .. }), "{unpaired}");
        if unpaired == "after B's save came" {
            forget(&a.data);
            a.device = "dev-a2";
        }
        romm.add(ROM, b"late run", Some("dev-a"));
        let uploads = romm.uploads.load(Ordering::Relaxed);
        assert_eq!(a.sync(&romm), two_saves(), "{unpaired}");
        assert_eq!(a.save().unwrap(), b"B", "{unpaired}: the save here plays on");
        a.play(b"B, played on", NOW + 200);
        assert_eq!(a.sync(&romm), two_saves(), "{unpaired}: asked until it is chosen");
        assert_eq!(a.save().unwrap(), b"B, played on");
        assert_eq!(romm.uploads.load(Ordering::Relaxed), uploads, "{unpaired}: nothing goes up before the choice");
        let book = Book::load(&a.data);
        assert_eq!((book.conflicts(), book.waiting(), book.to_retry()), (vec![ROM], vec![], vec![]), "{unpaired}");
        assert!(!book.save_on_romm(ROM, &crate::md5::hex(b"B, played on")));

        assert_eq!(choose(&a, &romm, choice::Choice::Ours), choice::Resolved::Done, "{unpaired}");
        assert_eq!(romm.newest(ROM).unwrap().bytes, b"B, played on");
        assert!(a.kept().contains(&b"late run".to_vec()), "{unpaired}: the other one is kept here");
        assert_eq!(a.sync(&romm), Outcome::Same);
        assert!(matches!(b.sync(&romm), Outcome::Fetched { .. }));
        assert_eq!(b.save().unwrap(), b"B, played on");
    }
}

#[test]
fn a_late_upload_can_be_taken_after_all() {
    let romm = Romm::default();
    let (a, _) = replaced_while_its_upload_was_lost(&romm);
    a.sync(&romm);
    romm.add(ROM, b"late run", Some("dev-a"));
    assert_eq!(a.sync(&romm), two_saves());
    romm.offline.store(true, Ordering::Relaxed);
    assert_eq!(choose(&a, &romm, choice::Choice::Romms), choice::Resolved::Offline(Failure::Unreachable));
    assert_eq!(a.save().unwrap(), b"B");
    romm.offline.store(false, Ordering::Relaxed);
    assert_eq!(choose(&a, &romm, choice::Choice::Romms), choice::Resolved::Done);
    assert_eq!(a.save().unwrap(), b"late run");
    assert!(a.kept().contains(&b"B".to_vec()));
    assert_eq!(a.sync(&romm), Outcome::Same);
}

/// A place whose program ends right after the save is in place, before anything else is written.
struct EndsAfterInstall<'a>(&'a dyn Place);

impl Place for EndsAfterInstall<'_> {
    fn read(&self) -> std::io::Result<Option<(Vec<u8>, u64)>> { self.0.read() }
    fn install(&self, _: &[u8], _: u64, _: &dyn Fn() -> Result<(), String>) -> Result<(), String> { unreachable!() }
    fn install_noted(&self, bytes: &[u8], at: u64, still: &dyn Fn() -> Result<(), String>, note: Note) -> Result<(), PlaceError> {
        self.0.install_noted(bytes, at, still, note)?;
        panic!("the power goes")
    }
    fn keep(&self, bytes: &[u8]) -> Result<(), String> { self.0.keep(bytes) }
    fn name(&self) -> String { self.0.name() }
    fn keeps_history(&self) -> bool { false }
    fn files(&self) -> Option<Files> { self.0.files() }
}

#[test]
fn an_older_choice_builds_on_the_head_of_that_time_even_after_a_power_cut() {
    for power_cut in [false, true] {
        for another_save_meanwhile in [false, true] {
            let case = format!("power cut: {power_cut}, another save: {another_save_meanwhile}");
            let romm = Romm::default();
            let (a, b) = replaced_while_its_upload_was_lost(&romm);
            assert!(matches!(a.sync(&romm), Outcome::KeptTheirs { .. }));
            // B played on and synced, then A's old upload arrived on top: B's is the one to choose.
            b.play(b"B later", NOW + 300);
            b.sync(&romm);
            let head = romm.add(ROM, b"late run", Some("dev-a"));
            assert_eq!(a.sync(&romm), two_saves(), "{case}");
            let seen = choice::open(&a.data, ROM, &a.place).unwrap();
            assert_eq!((seen.conflict.remote.md5.clone(), seen.conflict.head.save_id), (crate::md5::hex(b"B later"), head), "{case}");

            if power_cut {
                let gate = Gate::default();
                let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                    choice::resolve(&save_ctx(&romm, &a, &gate), ROM, None, &EndsAfterInstall(&a.place), &seen, choice::Choice::Romms, &AtomicBool::new(false))
                }));
                assert!(ended.is_err());
                assert!(undecided(&a.data, ROM));
            } else {
                assert_eq!(choose(&a, &romm, choice::Choice::Romms), choice::Resolved::Done, "{case}");
            }
            assert_eq!(a.save().unwrap(), b"B later", "{case}");

            // Offline, the game goes on from the chosen save.
            mark_played(&a.data, ROM);
            a.play(b"played on from B later", NOW + 400);
            romm.offline.store(true, Ordering::Relaxed);
            assert_eq!(a.sync(&romm), Outcome::Waiting(Failure::Unreachable), "{case}");
            romm.offline.store(false, Ordering::Relaxed);
            assert_eq!(Book::load(&a.data).games[&ROM].id, head, "{case}: built on RomM's head when it was chosen");

            let uploads = romm.uploads.load(Ordering::Relaxed);
            if another_save_meanwhile {
                romm.add(ROM, b"C", Some("dev-b"));
                assert_eq!(a.sync(&romm), two_saves(), "{case}: that one was never chosen against");
                assert_eq!(romm.uploads.load(Ordering::Relaxed), uploads, "{case}");
                assert_eq!(romm.newest(ROM).unwrap().bytes, b"C", "{case}");
            } else {
                assert_eq!(a.sync(&romm), Outcome::Sent, "{case}");
                assert_eq!(romm.newest(ROM).unwrap().bytes, b"played on from B later", "{case}");
            }
            assert_eq!(a.save().unwrap(), b"played on from B later", "{case}");
        }
    }
}

#[test]
fn a_choice_does_nothing_when_a_save_changed_since_it_was_shown() {
    let romm = Romm::default();
    let (a, _) = replaced_while_its_upload_was_lost(&romm);
    a.sync(&romm);
    romm.add(ROM, b"late run", Some("dev-a"));
    assert_eq!(a.sync(&romm), two_saves());
    let gate = Gate::default();
    let seen = choice::open(&a.data, ROM, &a.place).unwrap();
    let uploads = romm.uploads.load(Ordering::Relaxed);
    let stay = AtomicBool::new(false);
    for choice in [choice::Choice::Romms, choice::Choice::Ours] {
        a.play(b"B, played on", NOW + 200);
        assert_eq!(choice::resolve(&save_ctx(&romm, &a, &gate), ROM, None, &a.place, &seen, choice, &stay), choice::Resolved::Changed);
        assert_eq!(a.save().unwrap(), b"B, played on");
    }
    a.play(b"B", NOW + 100);
    romm.add(ROM, b"C", Some("dev-b"));
    for choice in [choice::Choice::Romms, choice::Choice::Ours] {
        assert_eq!(choice::resolve(&save_ctx(&romm, &a, &gate), ROM, None, &a.place, &seen, choice, &stay), choice::Resolved::Changed);
        assert_eq!(a.save().unwrap(), b"B");
    }
    assert_eq!(romm.uploads.load(Ordering::Relaxed), uploads);
    // The next sync knows RomM's new one.
    assert_eq!(a.sync(&romm), two_saves());
    assert_eq!(choice::open(&a.data, ROM, &a.place).unwrap().conflict.remote.md5, crate::md5::hex(b"C"));
}

/// The channel of a RomM 5.5: A's lost upload arrives on top of the browser's save that took its place on A.
fn late_upload_on_a_channel() -> (Pocket, Romm55Server) {
    let (a, server) = rescanned_game(b"agreed");
    let gate = Gate::default();
    a.play(b"late run", NOW + 200);
    assert!(matches!(sync_game(&save_ctx(&LostPost(&server), &a, &gate), ROM, &a.place), Outcome::Waiting(_)));
    let push = |bytes: &[u8], created: u64| server.browser_push(R55SneakBrowserPush { channel_id: "ch-new".into(), bytes: bytes.to_vec(), created, states: BTreeMap::new(), make_hardcore: false });
    push(b"browser", NOW + 300);
    assert!(matches!(sync_game(&save_ctx(&server, &a, &gate), ROM, &a.place), Outcome::KeptTheirs { .. }));
    push(b"late run", NOW + 400);
    server.rows.lock().unwrap().last_mut().unwrap().device = Some("dev-a".into());
    server.channels.lock().unwrap()[0].current.as_mut().unwrap().device_id = Some("dev-a".into());
    assert_eq!(sync_game(&save_ctx(&server, &a, &gate), ROM, &a.place), two_saves());
    assert_eq!(a.save().unwrap(), b"browser");
    (a, server)
}

#[test]
fn romm_55_a_choice_goes_over_exactly_the_head_that_was_shown() {
    let (a, server) = late_upload_on_a_channel();
    let head = server.channel("ch-new").unwrap().current.unwrap().id;
    // Somebody saves in the moment ours goes up: RomM refuses it, and nothing is lost.
    *server.sneak_push.lock().unwrap() = Some(R55SneakBrowserPush { channel_id: "ch-new".into(), bytes: b"sneaked in".to_vec(), created: NOW + 500, states: BTreeMap::new(), make_hardcore: false });
    assert_eq!(choose(&a, &server, choice::Choice::Ours), choice::Resolved::Changed);
    assert_eq!(server.last_manifest.lock().unwrap().as_ref().unwrap()["expected_current_id"].as_u64(), Some(head));
    assert_eq!(server.current_bytes("ch-new").unwrap(), b"sneaked in");
    assert_eq!(a.save().unwrap(), b"browser");

    let (a, server) = late_upload_on_a_channel();
    assert_eq!(choose(&a, &server, choice::Choice::Ours), choice::Resolved::Done);
    assert_eq!(server.current_bytes("ch-new").unwrap(), b"browser");
    let gate = Gate::default();
    assert_eq!(sync_game(&save_ctx(&server, &a, &gate), ROM, &a.place), Outcome::Same);

    let (a, server) = late_upload_on_a_channel();
    assert_eq!(choose(&a, &server, choice::Choice::Romms), choice::Resolved::Done);
    assert_eq!(a.save().unwrap(), b"late run");
    assert_eq!(sync_game(&save_ctx(&server, &a, &gate), ROM, &a.place), Outcome::Same);
}

#[test]
fn a_chosen_save_whose_answer_got_lost_is_settled_by_the_next_sync() {
    let romm = Romm::default();
    let (a, _) = replaced_while_its_upload_was_lost(&romm);
    a.sync(&romm);
    romm.add(ROM, b"late run", Some("dev-a"));
    assert_eq!(a.sync(&romm), two_saves());
    struct Unanswered<'a>(&'a Romm);
    impl Net for Unanswered<'_> {
        fn call(&self, m: &str, u: &str, t: Option<&str>, j: Option<&str>) -> Answer { self.0.call(m, u, t, j) }
        fn fetch(&self, u: &str, t: &str, p: &Path, s: u64, st: &AtomicBool, pr: &(dyn Fn(u64) + Sync)) -> Fetched { self.0.fetch(u, t, p, s, st, pr) }
        fn upload(&self, u: &str, t: &str, f: &str, n: &str, file: &Path) -> Answer {
            self.0.upload(u, t, f, n, file);
            Answer::none()
        }
    }
    assert_eq!(choose(&a, &Unanswered(&romm), choice::Choice::Ours), choice::Resolved::Unknown);
    a.play(b"B, played on", 1);
    assert_eq!(a.sync(&romm), Outcome::Sent, "the choice arrived, and later play goes on top of it");
    assert_eq!(romm.newest(ROM).unwrap().bytes, b"B, played on");
}

#[test]
fn nothing_is_replaced_while_its_open_upload_cannot_be_noted() {
    let romm = Romm::default();
    let (a, _) = replaced_while_its_upload_was_lost(&romm);
    let notes = crate::romm::dir(&a.data).join("late");
    std::fs::write(&notes, b"in the way").unwrap();
    assert!(matches!(a.sync(&romm), Outcome::Failed(_)));
    assert_eq!(a.save().unwrap(), b"late run");
    std::fs::remove_file(&notes).unwrap();
    assert!(matches!(a.sync(&romm), Outcome::KeptTheirs { .. }));
    assert_eq!(a.save().unwrap(), b"B");
}

#[test]
fn a_lost_book_never_lets_this_pockets_older_upload_replace_newer_play() {
    let romm = Romm::default();
    let a = Pocket::new("dev-a");
    a.play(b"first", NOW);
    assert_eq!(a.sync(&romm), Outcome::Sent);
    a.play(b"played on", NOW + 100);
    std::fs::write(Book::path(&a.data), b"{ torn").unwrap();
    assert_eq!(a.sync(&romm), two_saves());
    assert_eq!(a.save().unwrap(), b"played on");
    // Another Pocket's save is no upload of this one: that comes as at any first meeting.
    romm.add(ROM, b"B", Some("dev-b"));
    let b = Pocket::new("dev-a");
    std::fs::create_dir_all(crate::romm::dir(&b.data)).unwrap();
    std::fs::write(Book::path(&b.data), b"{ torn").unwrap();
    b.play(b"played on", NOW + 100);
    assert!(matches!(b.sync(&romm), Outcome::KeptTheirs { .. }));
}

/// The Android player's folders of one game: its save, and a Continue with its picture, one of armGBA's and one of a patched
/// edition.
struct Player {
    pocket: Pocket,
    states: PathBuf,
}

impl Player {
    fn new() -> Player {
        let mut pocket = Pocket::new("dev-a");
        let files = pocket._dir.path().join("files");
        let states = files.join("states/00000000000000aa");
        pocket.place = BackupPlace { sram_path: files.join("saves/00000000000000aa/Golden Sun.srm"), backups: files.join("backups"), states: Some(states.clone()) };
        std::fs::create_dir_all(states.join(".cores/armgba")).unwrap();
        for name in ["Golden Sun.pstate.auto.z", "Golden Sun.pstate.auto.z.png", ".cores/armgba/Golden Sun.pstate.auto.z", "Golden Sun.patch-0123abcd.pstate.auto.z"] {
            let path = states.join(name);
            if name.ends_with(".png") {
                std::fs::write(&path, name).unwrap();
            } else {
                crate::state_file::lay_out(&path, name.as_bytes()).unwrap();
            }
            std::fs::File::options().write(true).open(&path).unwrap().set_modified(std::time::UNIX_EPOCH + std::time::Duration::from_secs(NOW - 1_000)).unwrap();
        }
        Player { pocket, states }
    }

    fn moment(&self, name: &str) -> Option<String> {
        crate::state_file::read(&self.states.join(name)).ok().map(|b| String::from_utf8(b).unwrap())
    }

    fn continues(&self) -> [bool; 3] {
        ["Golden Sun.pstate.auto.z", ".cores/armgba/Golden Sun.pstate.auto.z", "Golden Sun.patch-0123abcd.pstate.auto.z"].map(|n| self.moment(n).as_deref() == Some(n))
    }
}

/// The program ends once the Continue made way, before the save's rename.
struct EndsBeforeRename<'a>(&'a Player);

impl Place for EndsBeforeRename<'_> {
    fn read(&self) -> std::io::Result<Option<(Vec<u8>, u64)>> {
        assert!(self.0.continues()[0], "the power goes");
        self.0.pocket.place.read()
    }
    fn install(&self, _: &[u8], _: u64, _: &dyn Fn() -> Result<(), String>) -> Result<(), String> { unreachable!() }
    fn install_noted(&self, bytes: &[u8], at: u64, still: &dyn Fn() -> Result<(), String>, note: Note) -> Result<(), PlaceError> {
        self.0.pocket.place.install_noted(bytes, at, still, note)
    }
    fn keep(&self, bytes: &[u8]) -> Result<(), String> { self.0.pocket.place.keep(bytes) }
    fn name(&self) -> String { self.0.pocket.place.name() }
    fn keeps_history(&self) -> bool { false }
    fn files(&self) -> Option<Files> { self.0.pocket.place.files() }
}

#[test]
fn the_continue_makes_way_for_romms_save_and_comes_back_when_that_never_came() {
    let romm = Romm::default();
    let (p, b) = (Player::new(), Pocket::new("dev-b"));
    let a = &p.pocket;
    a.play(b"start", NOW - 900);
    a.sync(&romm);
    b.sync(&romm);
    b.play(b"B", NOW + 100);
    b.sync(&romm);

    let gate = Gate::default();
    let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sync_game(&save_ctx(&romm, a, &gate), ROM, &EndsBeforeRename(&p))));
    assert!(ended.is_err());
    assert_eq!((a.save().unwrap(), p.continues()), (b"start".to_vec(), [false, false, true]), "ended in between");
    mark_played(&a.data, ROM);
    assert_eq!((a.save().unwrap(), p.continues()), (b"start".to_vec(), [true; 3]), "the old save starts with its own Continue");
    assert!(p.states.join("Golden Sun.pstate.auto.z.png").exists());
    assert!(!undecided(&a.data, ROM));

    assert!(matches!(a.sync(&romm), Outcome::Fetched { .. }));
    assert_eq!((a.save().unwrap(), p.continues()), (b"B".to_vec(), [false, false, true]), "no old Continue over the new save");
    let load = crate::frozen_phone::kept(&p.states.join("Golden Sun"));
    assert_eq!(load, vec![p.states.join("Golden Sun.pstate.auto.z.kept0")], "Load has it");
    assert_eq!(p.moment("Golden Sun.pstate.auto.z.kept0").as_deref(), Some("Golden Sun.pstate.auto.z"));
    assert!(p.states.join("Golden Sun.pstate.auto.z.kept0.png").exists(), "with its picture");
    assert_eq!(p.moment(".cores/armgba/Golden Sun.pstate.auto.z.kept0").as_deref(), Some(".cores/armgba/Golden Sun.pstate.auto.z"));
}

#[test]
fn a_save_the_card_did_not_confirm_is_finished_by_the_next_sync() {
    struct FolderFails<'a>(&'a BackupPlace);
    impl Place for FolderFails<'_> {
        fn read(&self) -> std::io::Result<Option<(Vec<u8>, u64)>> { self.0.read() }
        fn install(&self, _: &[u8], _: u64, _: &dyn Fn() -> Result<(), String>) -> Result<(), String> { unreachable!() }
        fn install_noted(&self, bytes: &[u8], at: u64, still: &dyn Fn() -> Result<(), String>, note: Note) -> Result<(), PlaceError> {
            self.0.install_noted(bytes, at, still, &mut |parks| {
                note(parks)?;
                crate::fsutil::dir_sync_fails_once();
                Ok(())
            })
        }
        fn keep(&self, bytes: &[u8]) -> Result<(), String> { self.0.keep(bytes) }
        fn name(&self) -> String { self.0.name() }
        fn keeps_history(&self) -> bool { false }
        fn files(&self) -> Option<Files> { self.0.files() }
    }
    let romm = Romm::default();
    let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
    a.play(b"start", NOW);
    a.sync(&romm);
    b.sync(&romm);
    b.play(b"B", NOW + 100);
    b.sync(&romm);
    let gate = Gate::default();
    let uploads = romm.uploads.load(Ordering::Relaxed);
    assert!(matches!(sync_game(&save_ctx(&romm, &a, &gate), ROM, &FolderFails(&a.place)), Outcome::Failed(_)));
    assert!(undecided(&a.data, ROM), "not said as done");
    assert_eq!(a.sync(&romm), Outcome::KeptTheirs { from: None }, "finished, and said then");
    assert_eq!((a.save().unwrap(), undecided(&a.data, ROM)), (b"B".to_vec(), false));
    assert_eq!(a.sync(&romm), Outcome::Same, "said once");
    assert_eq!(romm.uploads.load(Ordering::Relaxed), uploads);
}

#[test]
fn an_unclear_replacement_is_asked_about() {
    // The save's name lost the new save again, and another one lies there than before.
    let romm = Romm::default();
    let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
    a.play(b"start", NOW);
    a.sync(&romm);
    b.sync(&romm);
    b.play(b"B", NOW + 100);
    b.sync(&romm);
    struct EndsAtNote<'a>(&'a BackupPlace);
    impl Place for EndsAtNote<'_> {
        fn read(&self) -> std::io::Result<Option<(Vec<u8>, u64)>> { self.0.read() }
        fn install(&self, _: &[u8], _: u64, _: &dyn Fn() -> Result<(), String>) -> Result<(), String> { panic!("the power goes") }
        fn keep(&self, bytes: &[u8]) -> Result<(), String> { self.0.keep(bytes) }
        fn name(&self) -> String { self.0.name() }
        fn keeps_history(&self) -> bool { false }
        fn files(&self) -> Option<Files> { self.0.files() }
    }
    let gate = Gate::default();
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sync_game(&save_ctx(&romm, &a, &gate), ROM, &EndsAtNote(&a.place)))).is_err());
    a.play(b"from somewhere else", NOW + 50);
    assert_eq!(a.sync(&romm), two_saves());
    assert_eq!(a.save().unwrap(), b"from somewhere else");
    assert_eq!(Book::load(&a.data).conflict(ROM).unwrap().why, Why::Unfinished);
    assert_eq!(choose(&a, &romm, choice::Choice::Romms), choice::Resolved::Done);
    assert_eq!(a.save().unwrap(), b"B");
    assert!(a.kept().contains(&b"from somewhere else".to_vec()));
    assert_eq!(a.sync(&romm), Outcome::Same);
}

#[test]
fn a_power_cut_after_romms_save_went_through_the_history_never_asks() {
    // The launcher ends between the history's restore and the book: the game plays on from RomM's save, which then goes up
    // over the version it came from.
    let romm = Romm::default();
    let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
    let roms = a._dir.path().join("card");
    let sram = roms.join("gba/Golden Sun.srm");
    let states = roms.join("savestates");
    std::fs::create_dir_all(sram.parent().unwrap()).unwrap();
    std::fs::create_dir_all(states.join("gba")).unwrap();
    let write = |bytes: &[u8], time: u64| {
        std::fs::write(&sram, bytes).unwrap();
        set_file_time(&sram, time);
    };
    let place = HistoryPlace { history_root: roms.join("backup").join(crate::save_history::DIR_NAME), save_root: roms.clone(), states_dir: states.clone(), system: "gba".into(), rom_stem: "Golden Sun".into(), sram_path: sram.clone() };
    let gate = Gate::default();
    write(b"start", NOW);
    assert_eq!(sync_game(&save_ctx(&romm, &a, &gate), ROM, &place), Outcome::Sent);
    b.sync(&romm);
    b.play(b"B", NOW + 100);
    b.sync(&romm);
    let head = romm.newest(ROM).unwrap().id;
    let auto = states.join("gba/Golden Sun.pstate.auto.z");
    crate::state_file::lay_out(&auto, b"Continue of the old save").unwrap();
    set_file_time(&auto, NOW - 10);

    let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sync_game(&save_ctx(&romm, &a, &gate), ROM, &EndsAfterInstall(&place))));
    assert!(ended.is_err());
    assert_eq!(std::fs::read(&sram).unwrap(), b"B");
    assert!(!auto.exists(), "no old Continue over the new save");
    mark_played(&a.data, ROM);
    write(b"played on from B", NOW + 200);
    romm.offline.store(true, Ordering::Relaxed);
    assert_eq!(sync_game(&save_ctx(&romm, &a, &gate), ROM, &place), Outcome::Waiting(Failure::Unreachable));
    assert_eq!(Book::load(&a.data).games[&ROM].id, head);
    romm.offline.store(false, Ordering::Relaxed);
    assert_eq!(sync_game(&save_ctx(&romm, &a, &gate), ROM, &place), Outcome::Sent);
    assert_eq!(romm.newest(ROM).unwrap().bytes, b"played on from B");
}

#[test]
fn a_renamed_games_save_that_romm_leaves_below_an_older_one_is_not_replaced_by_it() {
    let (a, server) = rescanned_game(b"older remote");
    let gate = Gate::default();
    a.play(b"agreed", NOW + 200);
    server.freeze_current_with_legacy_decoy.store(true, Ordering::Relaxed);
    for _ in 0..2 {
        assert_eq!(sync_game(&save_ctx(&server, &a, &gate), ROM, &a.place), Outcome::Failed(NOT_ON_TOP.into()));
        assert_eq!(a.save().unwrap(), b"agreed");
        assert_eq!(server.current_bytes("ch-new").unwrap(), b"older remote");
    }
    server.freeze_current_with_legacy_decoy.store(false, Ordering::Relaxed);
    assert_eq!(sync_game(&save_ctx(&server, &a, &gate), ROM, &a.place), Outcome::KeptOurs);
    assert_eq!((a.save().unwrap(), server.current_bytes("ch-new").unwrap()), (b"agreed".to_vec(), b"agreed".to_vec()));
}

#[test]
fn an_answered_retry_does_not_answer_for_the_first_upload_of_the_same_save() {
    let romm = Romm::default();
    let a = Pocket::new("dev-a");
    let gate = Gate::default();
    a.play(b"start", NOW);
    a.sync(&romm);
    a.play(b"twice", NOW + 10);
    for _ in 0..2 {
        assert!(matches!(sync_game(&save_ctx(&LostPost(&romm), &a, &gate), ROM, &a.place), Outcome::Waiting(_)));
    }
    assert_eq!(a.sync(&romm), Outcome::Sent);
    a.play(b"played on", NOW + 20);
    assert_eq!(a.sync(&romm), Outcome::Sent);
    // The first request arrives only now.
    romm.add(ROM, b"twice", Some("dev-a"));
    assert_eq!(a.sync(&romm), two_saves());
    assert_eq!(a.save().unwrap(), b"played on");
}

#[test]
fn a_late_upload_is_known_by_the_id_it_was_sent_with_after_pairing_again() {
    let romm = Romm::default();
    let (mut a, _) = replaced_while_its_upload_was_lost(&romm);
    // The same account, another id for this Pocket, and one more upload without an answer before anything else came.
    a.device = "dev-a2";
    a.play(b"later run", NOW + 20);
    let gate = Gate::default();
    struct NoSaveThere<'a>(&'a Romm);
    impl Net for NoSaveThere<'_> {
        fn call(&self, m: &str, u: &str, t: Option<&str>, j: Option<&str>) -> Answer {
            if u.contains("/api/saves?") { Answer { status: 200, body: b"[]".to_vec() } } else { self.0.call(m, u, t, j) }
        }
        fn fetch(&self, _: &str, _: &str, _: &Path, _: u64, _: &AtomicBool, _: &(dyn Fn(u64) + Sync)) -> Fetched { Fetched::Unreachable }
        fn upload(&self, _: &str, _: &str, _: &str, _: &str, _: &Path) -> Answer { Answer::none() }
    }
    assert!(matches!(sync_game(&save_ctx(&NoSaveThere(&romm), &a, &gate), ROM, &a.place), Outcome::Waiting(_)));
    assert!(matches!(a.sync(&romm), Outcome::KeptTheirs { .. }));
    for (bytes, device) in [(b"late run".as_slice(), "dev-a"), (b"later run", "dev-a2")] {
        romm.add(ROM, bytes, Some(device));
        assert_eq!(a.sync(&romm), two_saves(), "{device}");
        assert_eq!(a.save().unwrap(), b"B");
        assert_eq!(Book::load(&a.data).conflict(ROM).unwrap().why, Why::LateUpload);
    }
}

#[test]
fn a_replacement_stays_noted_until_the_book_is_certainly_on_the_card() {
    /// The card stops confirming folders once the save is in place.
    struct ThenFoldersFail<'a>(&'a BackupPlace);
    impl Place for ThenFoldersFail<'_> {
        fn read(&self) -> std::io::Result<Option<(Vec<u8>, u64)>> { self.0.read() }
        fn install(&self, _: &[u8], _: u64, _: &dyn Fn() -> Result<(), String>) -> Result<(), String> { unreachable!() }
        fn install_noted(&self, bytes: &[u8], at: u64, still: &dyn Fn() -> Result<(), String>, note: Note) -> Result<(), PlaceError> {
            self.0.install_noted(bytes, at, still, note)?;
            crate::fsutil::dir_syncs_fail(true);
            Ok(())
        }
        fn keep(&self, bytes: &[u8]) -> Result<(), String> { self.0.keep(bytes) }
        fn name(&self) -> String { self.0.name() }
        fn keeps_history(&self) -> bool { false }
        fn files(&self) -> Option<Files> { self.0.files() }
    }
    let romm = Romm::default();
    let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
    a.play(b"start", NOW);
    a.sync(&romm);
    b.sync(&romm);
    b.play(b"B", NOW + 100);
    b.sync(&romm);
    let gate = Gate::default();
    let first = sync_game(&save_ctx(&romm, &a, &gate), ROM, &ThenFoldersFail(&a.place));
    let saved = Book::default().save(&a._dir.path().join("another"));
    crate::fsutil::dir_syncs_fail(false);
    assert!(matches!(first, Outcome::Failed(_)), "{first:?}");
    assert!(saved.is_err(), "a book the card didn't confirm isn't saved");
    assert_eq!((a.save().unwrap(), undecided(&a.data, ROM)), (b"B".to_vec(), true));
    // The book's bytes are there already, but nobody confirmed them: they are written again before the note goes.
    crate::fsutil::card_refuses(&Book::path(&a.data), 5);
    let second = a.sync(&romm);
    crate::fsutil::card_works_again(&Book::path(&a.data));
    assert!(matches!(second, Outcome::Failed(_)), "{second:?}");
    assert!(undecided(&a.data, ROM));
    assert_eq!(a.sync(&romm), Outcome::KeptTheirs { from: None });
    assert_eq!((a.sync(&romm), undecided(&a.data, ROM)), (Outcome::Same, false));
}

#[test]
fn a_continue_that_is_not_certainly_back_keeps_the_note_of_it() {
    let romm = Romm::default();
    let (p, b) = (Player::new(), Pocket::new("dev-b"));
    let a = &p.pocket;
    a.play(b"start", NOW - 900);
    a.sync(&romm);
    b.sync(&romm);
    b.play(b"B", NOW + 100);
    b.sync(&romm);
    let gate = Gate::default();
    assert!(std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sync_game(&save_ctx(&romm, a, &gate), ROM, &EndsBeforeRename(&p)))).is_err());
    crate::fsutil::dir_syncs_fail(true);
    mark_played(&a.data, ROM);
    crate::fsutil::dir_syncs_fail(false);
    assert!(undecided(&a.data, ROM), "the card didn't confirm it");
    mark_played(&a.data, ROM);
    assert_eq!((undecided(&a.data, ROM), p.continues()), (false, [true; 3]));

    // A name that can't be looked at or moved: the note says where the moment is.
    let (from, to) = (p.states.join("Golden Sun.pstate.auto.z"), p.states.join("Golden Sun.pstate.auto.z.kept0"));
    let park = Park::of(&from, &to).unwrap().unwrap();
    let (mut nowhere, mut unnamed) = (park.clone(), park.clone());
    nowhere.from = p.states.join("gone/Golden Sun.pstate.auto.z");
    unnamed.to = from.with_file_name("x".repeat(300));
    std::fs::rename(&from, &to).unwrap();
    assert!(op::unpark(&[nowhere]).is_err());
    assert!(op::unpark(&[unnamed]).is_err());
    assert_eq!(op::unpark(&[park]), Ok(()));
    assert!(from.exists());
}

#[test]
fn a_link_to_the_save_itself_is_no_backup_of_it() {
    let link = std::os::unix::fs::symlink::<&Path, &Path>;
    let romm = Romm::default();
    let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
    a.play(b"start", NOW);
    a.sync(&romm);
    b.sync(&romm);
    b.play(b"B", NOW + 100);
    b.sync(&romm);
    a.place.keep(b"makes the folder").unwrap();
    let romm_dir = a.place.backups.join("romm");
    let day = std::fs::read_dir(&romm_dir).unwrap().next().unwrap().unwrap().path();

    // The day's folder leads to the save's own.
    std::fs::rename(&day, day.with_extension("aside")).unwrap();
    link(a.place.sram_path.parent().unwrap(), &day).unwrap();
    assert!(matches!(a.sync(&romm), Outcome::Failed(_)));
    assert_eq!(a.save().unwrap(), b"start");
    std::fs::remove_file(&day).unwrap();
    std::fs::rename(day.with_extension("aside"), &day).unwrap();

    // The name in it leads to the save.
    std::fs::remove_file(day.join("Golden Sun.srm")).unwrap();
    link(&a.place.sram_path, &day.join("Golden Sun.srm")).unwrap();
    assert!(matches!(a.sync(&romm), Outcome::Fetched { .. } | Outcome::KeptTheirs { .. }));
    assert_eq!(a.save().unwrap(), b"B");
    assert_eq!(std::fs::read(day.join("Golden Sun (1).srm")).unwrap(), b"start", "a copy of its own");
}

#[test]
fn a_choice_counts_only_for_the_very_snapshot_that_was_shown() {
    for choice in [choice::Choice::Ours, choice::Choice::Romms] {
        let (a, server) = late_upload_on_a_channel();
        let uploads = server.snapshot_uploads.load(Ordering::Relaxed);
        // A new snapshot with the same save on top: somebody was there since.
        server.channels.lock().unwrap()[0].current.as_mut().unwrap().id = 990;
        assert_eq!(choose(&a, &server, choice), choice::Resolved::Changed);
        assert_eq!(a.save().unwrap(), b"browser");
        assert_eq!(server.snapshot_uploads.load(Ordering::Relaxed), uploads);
        let gate = Gate::default();
        assert_eq!(sync_game(&save_ctx(&server, &a, &gate), ROM, &a.place), two_saves());
        assert_eq!(Book::load(&a.data).conflict(ROM).unwrap().head.snapshot_id, Some(990));
        assert_eq!(choose(&a, &server, choice), choice::Resolved::Done);
    }
}

#[test]
fn an_older_choice_never_goes_over_the_same_bytes_saved_again_elsewhere() {
    for while_sending in [false, true] {
        let romm = Romm::default();
        let (a, b) = replaced_while_its_upload_was_lost(&romm);
        a.sync(&romm);
        b.play(b"B later", NOW + 300);
        b.sync(&romm);
        romm.add(ROM, b"late run", Some("dev-a"));
        assert_eq!(a.sync(&romm), two_saves());
        assert_eq!(choose(&a, &romm, choice::Choice::Romms), choice::Resolved::Done);
        assert_eq!(a.save().unwrap(), b"B later");
        assert!(a.kept().contains(&b"late run".to_vec()), "the one on top is kept here too");
        let uploads = romm.uploads.load(Ordering::Relaxed);
        if while_sending {
            *romm.sneak.lock().unwrap() = Some(b"late run".to_vec());
        } else {
            romm.add(ROM, b"late run", Some("dev-b"));
        }
        assert_eq!(a.sync(&romm), two_saves(), "while sending: {while_sending}");
        assert_eq!(romm.uploads.load(Ordering::Relaxed), uploads + u64::from(while_sending), "sent once at most, never again over it");
        let top = romm.newest(ROM).unwrap();
        assert_eq!((top.bytes.as_slice(), top.device.as_deref()), (b"late run".as_slice(), Some("dev-b")));
        assert_eq!(a.save().unwrap(), b"B later");
        assert_eq!(choose(&a, &romm, choice::Choice::Ours), choice::Resolved::Done);
        assert_eq!(romm.newest(ROM).unwrap().bytes, b"B later");
    }
}

#[test]
fn power_lost_while_an_arrived_upload_is_noted_does_not_answer_for_the_other_one() {
    struct EndsAtLabel<'a>(&'a Romm);
    impl Net for EndsAtLabel<'_> {
        fn call(&self, m: &str, u: &str, t: Option<&str>, j: Option<&str>) -> Answer {
            assert_ne!(m, "PUT", "the power goes");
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
    let gate = Gate::default();
    a.play(b"start", NOW);
    a.sync(&romm);
    a.play(b"twice", NOW + 10);
    for _ in 0..2 {
        assert!(matches!(sync_game(&save_ctx(&LostPost(&romm), &a, &gate), ROM, &a.place), Outcome::Waiting(_)));
    }
    // One of the two arrives, and the sync that sees it ends before both sides are noted to agree.
    romm.add(ROM, b"twice", Some("dev-a"));
    for _ in 0..2 {
        let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| sync_game(&save_ctx(&EndsAtLabel(&romm), &a, &gate), ROM, &a.place)));
        assert!(ended.is_err());
        assert_eq!(Book::load(&a.data).games[&ROM].posts.len(), 2, "nothing is half noted");
    }
    assert_eq!(a.sync(&romm), Outcome::Same);
    a.play(b"played on", NOW + 20);
    assert_eq!(a.sync(&romm), Outcome::Sent);
    // The other one arrives only now.
    romm.add(ROM, b"twice", Some("dev-a"));
    assert_eq!(a.sync(&romm), two_saves());
    assert_eq!(a.save().unwrap(), b"played on");
}

#[test]
fn a_backup_folder_that_is_a_link_is_never_written_through() {
    for linked in ["", "romm"] {
        let romm = Romm::default();
        let (a, b) = (Pocket::new("dev-a"), Pocket::new("dev-b"));
        a.play(b"start", NOW);
        a.sync(&romm);
        b.sync(&romm);
        b.play(b"B", NOW + 100);
        b.sync(&romm);
        let elsewhere = a._dir.path().join("elsewhere");
        std::fs::create_dir(&elsewhere).unwrap();
        let link = if linked.is_empty() { a.place.backups.clone() } else { a.place.backups.join(linked) };
        std::fs::create_dir_all(link.parent().unwrap()).unwrap();
        std::os::unix::fs::symlink(&elsewhere, &link).unwrap();
        assert!(matches!(a.sync(&romm), Outcome::Failed(_)), "{linked:?}");
        assert_eq!(a.save().unwrap(), b"start", "{linked:?}");
        assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0, "{linked:?}: nothing was made there");
        std::fs::remove_file(&link).unwrap();
        assert!(matches!(a.sync(&romm), Outcome::Fetched { .. }), "{linked:?}");
        assert_eq!((a.save().unwrap(), a.kept()), (b"B".to_vec(), vec![b"start".to_vec()]), "{linked:?}");
    }
}

#[test]
fn after_a_damaged_book_a_game_stays_undecided_until_its_own_sync_worked() {
    let romm = Romm::default();
    let a = Pocket::new("dev-a");
    a.play(b"start", NOW);
    a.sync(&romm);
    assert!(!undecided(&a.data, ROM));
    std::fs::write(Book::path(&a.data), b"{ torn").unwrap();
    assert!(undecided(&a.data, ROM));

    // The sync lays it aside, writes a new one and doesn't get through; the page's switch writes it too.
    romm.offline.store(true, Ordering::Relaxed);
    assert!(matches!(a.sync(&romm), Outcome::Waiting(_)));
    update_book(&a.data, |b| b.on = Some(true));
    assert!(serde_json::from_slice::<Book>(&std::fs::read(Book::path(&a.data)).unwrap()).is_ok());
    assert!(undecided(&a.data, ROM));
    // The same when the power went before the new one was written.
    std::fs::remove_file(Book::path(&a.data)).unwrap();
    assert!(undecided(&a.data, ROM));

    romm.offline.store(false, Ordering::Relaxed);
    assert_eq!(a.sync(&romm), Outcome::Same);
    assert!(!undecided(&a.data, ROM));
    // Another game wasn't asked about yet; one without a save anywhere is settled by its sync as well.
    assert!(undecided(&a.data, ROM + 1));
    std::fs::remove_file(&a.place.sram_path).unwrap();
    let gate = Gate::default();
    assert_eq!(sync_game(&save_ctx(&romm, &a, &gate), ROM + 1, &a.place), Outcome::Same);
    assert!(!undecided(&a.data, ROM + 1));
}
